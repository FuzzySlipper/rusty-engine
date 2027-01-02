//! Generated direct bridge for the canonical runtime voxel scene.
//!
//! This family works on the Spatial session's scene rather than owning a
//! second voxel store. Edits and residency changes mutate that scene in place,
//! so collision, character motion and Dynamics see them directly.

use std::{collections::HashMap, ffi::c_void, sync::Arc, time::Instant};

use crate::composition::borrowed_slice;
use crate::operation_diagnostics::serve;
use core_space::{ChunkDims, GridId, LocalVoxelCoord, VoxelCoord, VoxelRegion};
use csharp_engine_abi::*;
use engine_spatial::{
    EdgeCrossing, LooseSearch, MaterialSurface, SurfaceCharacter, SurfaceMaterials,
    SurfaceMeshOptions, TerrainLayers, VertexPlacement, VoxelChunkIdentity,
    VoxelChunkResidencyApplyError, VoxelChunkResidencyOperation, VoxelChunkResidencyRejection,
    VoxelChunkResidencyService, VoxelDensityApplyError, VoxelDensityEdit, VoxelDensityEditService,
    VoxelDensityOperation, VoxelDensityRejection, VoxelDensityShape, VoxelEdit,
    VoxelEditApplyError, VoxelEditRejection,
};
use svc_volume::VoxelChunk;

use crate::{
    composition::CsharpEngineServicesError,
    debris::{Drawn, Flight, Gone, Grid, HIT},
    spatial::RuntimeSpatialBridge,
    voxel_bodies::value,
};

/// The voxels that `edits` take out of `scene`, as they are before: of several
/// edits of a cell the last one holds. `hits` are the edits'.
fn cleared(
    scene: &engine_spatial::VoxelCollisionScene,
    edits: &[VoxelEdit],
    hits: &[NativeVoxelDebrisHit],
) -> Vec<Gone> {
    let passes = scene.noncollidable_materials();
    let last: HashMap<_, _> = (edits.iter().enumerate())
        .map(|(index, edit)| (edit.address(), index))
        .collect();
    (edits.iter().enumerate())
        .filter(|(index, edit)| {
            matches!(edit, VoxelEdit::Clear { .. }) && last[&edit.address()] == *index
        })
        .map(|(index, edit)| (hits.get(index).copied().unwrap_or(HIT), edit.address()))
        .filter(|(hit, _)| hit.share > 0.0)
        .filter_map(|(hit, cell)| {
            let voxel = scene.material_voxel(cell)?;
            // Water and the like break into nothing.
            if passes.contains(&voxel.material_slot) {
                return None;
            }
            Some(Gone {
                cell,
                value: value(u32::from(voxel.material_slot), u32::from(voxel.state)).ok()?,
                hit,
            })
        })
        .collect()
}

impl RuntimeSpatialBridge {
    fn read_voxel_scene(
        &mut self,
        request: NativeVoxelSceneReadRequest,
    ) -> Result<NativeVoxelSceneReadout, CsharpEngineServicesError> {
        let session = self.session_mut(request.session)?;
        let scene = session.scene.as_ref();
        let update = scene.mesh_update();
        Ok(NativeVoxelSceneReadout {
            present: true,
            voxel_size: scene.voxel_size(),
            chunk_size: scene.chunk_size(),
            source_revision: scene.source_revision().raw(),
            collision_revision: scene.projection_revisions().collision().raw(),
            mesh_revision: scene.projection_revisions().mesh().raw(),
            projection_version: scene.projection_version(),
            resident_chunk_count: scene.resident_chunk_count() as u64,
            collider_chunk_count: scene.collider_chunk_count() as u64,
            solid_voxel_count: scene.solid_voxel_count() as u64,
            dirty_chunk_count: narrow(update.dirty_chunks.len()),
            rebuilt_mesh_chunks: narrow(update.rebuilt_chunks),
            reused_mesh_chunks: narrow(update.reused_chunks),
            removed_mesh_chunks: narrow(update.removed_chunks),
            mesh_microseconds: update.mesh_microseconds,
            multi_loop_cells: scene.multi_loop_cells(),
        })
    }

    fn configure_voxel_material_surfaces(
        &mut self,
        request: &NativeVoxelMaterialSurfaceRequest,
    ) -> Result<NativeVoxelSceneReadout, CsharpEngineServicesError> {
        let materials = unsafe {
            crate::composition::borrowed_slice(
                request.materials,
                request.materials_len,
                "voxel material surfaces",
            )
        }?;
        let invalid = |message: &str| voxel_error("CSHARP_VOXEL_MATERIAL_SURFACE", message);
        let entries = materials
            .iter()
            .map(|material| {
                let slot = u16::try_from(material.material_slot)
                    .map_err(|_| invalid("material slot must be in 0..=65535"))?;
                Ok((
                    slot,
                    MaterialSurface {
                        mode: crate::spatial::surface_mode(material.mode),
                        character: surface_character(material.character),
                    },
                ))
            })
            .collect::<Result<Vec<_>, CsharpEngineServicesError>>()?;
        let materials =
            SurfaceMaterials::new(entries).map_err(|error| invalid(&error.to_string()))?;
        let session = self.session_mut(request.session)?;
        let options = SurfaceMeshOptions {
            mode: crate::spatial::surface_mode(request.mode),
            materials,
            ..session.scene.mesh_options().clone()
        };
        // The surface hash in the collision navigation key changes, so the
        // next collision navigation publication derives everything.
        self.edit_scene(request.session, |session| {
            Arc::make_mut(&mut session.scene).set_mesh_options(options)
        })?
        .map_err(|error| invalid(&error.to_string()))?;
        self.read_voxel_scene(NativeVoxelSceneReadRequest {
            session: request.session,
        })
    }

    fn configure_voxel_terrain_layers(
        &mut self,
        request: &NativeVoxelTerrainLayerRequest,
    ) -> Result<NativeVoxelSceneReadout, CsharpEngineServicesError> {
        let slots = unsafe {
            crate::composition::borrowed_slice(
                request.slots,
                request.slots_len,
                "voxel terrain layer slots",
            )
        }?;
        let layers = unsafe {
            crate::composition::borrowed_slice(
                request.layers,
                request.layers_len,
                "voxel terrain layer indices",
            )
        }?;
        let invalid = |message: &str| voxel_error("CSHARP_VOXEL_TERRAIN_LAYERS", message);
        let terrain_layers = if slots.is_empty() && layers.is_empty() {
            None
        } else {
            let slots = slots
                .iter()
                .map(|slot| {
                    u16::try_from(*slot).map_err(|_| invalid("material slot must be in 0..=65535"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            let cells = u8::try_from(request.transition_cells)
                .map_err(|_| invalid("transition must be 1 to 4 voxels"))?;
            let terrain_layers = if layers.is_empty() {
                TerrainLayers::new(slots, cells)
            } else {
                let layers = layers
                    .iter()
                    .map(|layer| u8::try_from(*layer).map_err(|_| invalid("layer must be 0 to 31")))
                    .collect::<Result<Vec<_>, _>>()?;
                TerrainLayers::mapped(slots, layers, cells)
            };
            Some(terrain_layers.map_err(|error| invalid(&error.to_string()))?)
        };
        let session = self.session_mut(request.session)?;
        let chunk_size = session.scene.chunk_size();
        if terrain_layers
            .as_ref()
            .is_some_and(|layers| u32::from(layers.transition_cells()) + 1 >= chunk_size)
        {
            return Err(invalid(
                "a transition must be shorter than the chunk size less one voxel",
            ));
        }
        let options = SurfaceMeshOptions {
            terrain_layers,
            ..session.scene.mesh_options().clone()
        };
        self.edit_scene(request.session, |session| {
            Arc::make_mut(&mut session.scene).set_mesh_options(options)
        })?
        .map_err(|error| invalid(&error.to_string()))?;
        self.read_voxel_scene(NativeVoxelSceneReadRequest {
            session: request.session,
        })
    }

    fn configure_voxel_vertex_occlusion(
        &mut self,
        request: &NativeVoxelVertexOcclusionRequest,
    ) -> Result<NativeVoxelSceneReadout, CsharpEngineServicesError> {
        let session = self.session_mut(request.session)?;
        let options = SurfaceMeshOptions {
            // Within 0 to 1; NaN is 0, off.
            vertex_occlusion: if request.strength.is_nan() {
                0.0
            } else {
                request.strength.clamp(0.0, 1.0)
            },
            ..session.scene.mesh_options().clone()
        };
        self.edit_scene(request.session, |session| {
            Arc::make_mut(&mut session.scene).set_mesh_options(options)
        })?
        .map_err(|error| voxel_error("CSHARP_VOXEL_VERTEX_OCCLUSION", error.to_string()))?;
        self.read_voxel_scene(NativeVoxelSceneReadRequest {
            session: request.session,
        })
    }

    fn apply_voxel_density_edits(
        &mut self,
        request: &NativeVoxelDensityTransaction,
    ) -> Result<NativeVoxelDensityReceipt, CsharpEngineServicesError> {
        let edits = unsafe {
            crate::composition::borrowed_slice(
                request.edits,
                request.edits_len,
                "voxel density edits",
            )
        }?;
        let densities = unsafe {
            crate::composition::borrowed_slice(
                request.densities,
                request.densities_len,
                "voxel densities",
            )
        }?;
        let materials = unsafe {
            crate::composition::borrowed_slice(
                request.materials,
                request.materials_len,
                "voxel density materials",
            )
        }?;
        let edits = edits
            .iter()
            .map(|edit| native_density_edit(edit, densities, materials))
            .collect::<Result<Vec<_>, _>>()?;
        self.apply_density(request.session, &edits)
    }

    /// Stamp an implicit field node into a session's densities (#9505): sample
    /// the node at the centres of the stamp box's voxels, divide each value
    /// by the field's gradient into a distance, and apply it as a brush.
    fn stamp_voxel_implicit(
        &mut self,
        request: &NativeVoxelImplicitStampRequest,
    ) -> Result<NativeVoxelDensityReceipt, CsharpEngineServicesError> {
        let refuse = |message: &str| voxel_error("CSHARP_VOXEL_IMPLICIT_STAMP", message);
        let vector = |value: NativeVec3| [value.x, value.y, value.z].map(f64::from);
        let low = vector(request.bounds_min);
        let high = vector(request.bounds_max);
        // NaN would stamp the origin voxel, and an infinite bound overflows
        // the box's voxel count. A box without volume covers no voxels.
        if !low.iter().chain(&high).all(|value| value.is_finite()) {
            return Err(refuse("stamp bounds must be finite"));
        }
        let material_slot = u16::try_from(request.material_slot)
            .map_err(|_| refuse("stamp material slot exceeds the slot limit"))?;
        let operation = density_operation(request.operation, request.strength);
        let implicit = self
            .sibling_implicit
            .ok_or_else(|| refuse("voxel stamps have no ImplicitSurfaces owner"))?;
        // SAFETY: bind_implicit points at the sibling owner retained by
        // EngineServiceSet; the field is cloned out within this call.
        let (field, node) = unsafe { &mut *implicit }.stamp_field(request.field, request.node)?;
        let session = self.session_mut(request.session)?;
        let scene = session.scene.as_ref();
        let (min, size) = engine_spatial::density_stamp_box(scene, low, high, operation);
        let count = engine_spatial::voxel_count(size.iter().map(|value| u64::from(*value)));
        // Crash guard: the stamp allocates a sample per voxel.
        if count == 0 || count > engine_spatial::MAX_DENSITY_EDIT_VOXELS {
            return Err(refuse("a stamp covers 1 to 16,777,216 voxels"));
        }
        let mut points = Vec::with_capacity(count as usize);
        for z in 0..i64::from(size[2]) {
            for y in 0..i64::from(size[1]) {
                for x in 0..i64::from(size[0]) {
                    let at = engine_spatial::density_voxel_center(
                        scene,
                        [min[0] + x, min[1] + y, min[2] + z],
                    );
                    points.push(at.map(|value| value as f32));
                }
            }
        }
        let voxel_size = scene.voxel_size() as f32;
        let distances: Vec<f32> = field
            .sample_gradients(node, &points)
            .map_err(|error| voxel_error("CSHARP_VOXEL_IMPLICIT_STAMP", error.0))?
            .into_iter()
            .map(|(value, gradient)| stamp_distance(value, gradient, voxel_size))
            .collect();
        // The field's normal where its surface crosses each voxel edge of the
        // box (#9504), out of the solid the stamp leaves.
        let (sx, sy) = (size[0] as usize, size[1] as usize);
        let stride = [1, sx, sx * sy];
        let mut crossings = Vec::new();
        let mut crossing_points = Vec::new();
        for (index, here) in distances.iter().enumerate() {
            let at = [index % sx, (index / sx) % sy, index / (sx * sy)];
            for axis in 0..3 {
                if at[axis] + 1 >= size[axis] as usize {
                    continue;
                }
                let there = distances[index + stride[axis]];
                if (*here < 0.0) == (there < 0.0) {
                    continue;
                }
                let t = here / (here - there);
                let mut point = points[index];
                point[axis] += t * voxel_size;
                crossings.push((index as u32, axis as u8, t.clamp(0.0, 1.0)));
                crossing_points.push(point);
            }
        }
        let outward = if operation == VoxelDensityOperation::Subtract {
            -1.0
        } else {
            1.0
        };
        let crossings = field
            .sample_gradients(node, &crossing_points)
            .map_err(|error| voxel_error("CSHARP_VOXEL_IMPLICIT_STAMP", error.0))?
            .into_iter()
            .zip(crossings)
            .filter_map(|((_, gradient), (index, axis, at))| {
                let length = (gradient[0] * gradient[0]
                    + gradient[1] * gradient[1]
                    + gradient[2] * gradient[2])
                    .sqrt();
                (length.is_finite() && length > f32::EPSILON).then(|| {
                    engine_spatial::StampCrossing {
                        index,
                        axis,
                        crossing: engine_spatial::EdgeCrossing {
                            at,
                            normal: gradient.map(|value| value / length * outward),
                        },
                    }
                })
            })
            .collect();
        self.apply_density(
            request.session,
            &[VoxelDensityEdit::Stamp {
                min,
                size,
                distances,
                crossings,
                operation,
                material_slot,
            }],
        )
    }

    fn apply_density(
        &mut self,
        session: NativeSpatialSessionHandle,
        edits: &[VoxelDensityEdit],
    ) -> Result<NativeVoxelDensityReceipt, CsharpEngineServicesError> {
        self.edit_scene(session, |session| {
            session.change_collision(|scene| match VoxelDensityEditService::apply(scene, edits) {
                Ok(receipt) => {
                    let changed = collision_reach(
                        scene,
                        voxel_box(scene, receipt.changed_min, receipt.changed_max_inclusive),
                    );
                    (Ok(native_density_receipt(scene, &receipt)), vec![changed])
                }
                Err(VoxelDensityApplyError::Rejected(VoxelDensityRejection::NoChanges)) => {
                    let revision = scene.source_revision().raw();
                    (
                        Ok(NativeVoxelDensityReceipt {
                            status: NativeVoxelEditStatus::NoChanges,
                            revision_before: revision,
                            accepted_revision: revision,
                            solid_voxel_count: scene.solid_voxel_count() as u64,
                            ..Default::default()
                        }),
                        Vec::new(),
                    )
                }
                Err(error) => (
                    Err(voxel_error("CSHARP_VOXEL_DENSITY_EDIT", error.to_string())),
                    Vec::new(),
                ),
            })
        })?
    }

    fn read_voxel_densities(
        &mut self,
        request: NativeVoxelDensityReadRequest,
    ) -> Result<NativeVoxelDensityResult, CsharpEngineServicesError> {
        let count = engine_spatial::voxel_count(
            [request.size_x, request.size_y, request.size_z].map(u64::from),
        );
        // Crash guard: the read allocates its result per voxel.
        if count == 0 || count > engine_spatial::MAX_DENSITY_EDIT_VOXELS {
            return Err(voxel_error(
                "CSHARP_VOXEL_DENSITY_READ",
                "a density read covers 1 to 16,777,216 voxels",
            ));
        }
        let min = address(request.min);
        let session = self.session_mut(request.session)?;
        let scene = session.scene.as_ref();
        let mut samples = Vec::with_capacity(count as usize);
        for z in 0..i64::from(request.size_z) {
            for y in 0..i64::from(request.size_y) {
                for x in 0..i64::from(request.size_x) {
                    let at = [min[0] + x, min[1] + y, min[2] + z];
                    samples.push(match scene.density(at) {
                        Some(density) => NativeVoxelDensitySample {
                            density,
                            material_slot: scene
                                .material_voxel(at)
                                .map_or(0, |voxel| u32::from(voxel.material_slot)),
                            resident: true,
                        },
                        None => NativeVoxelDensitySample {
                            density: engine_spatial::DEFAULT_DENSITY_MAGNITUDE,
                            material_slot: 0,
                            resident: false,
                        },
                    });
                }
            }
        }
        let result = NativeVoxelDensityResult {
            samples: samples.as_ptr(),
            samples_len: samples.len(),
        };
        self.borrowed.hold(samples);
        Ok(result)
    }

    fn read_voxel_crossings(
        &mut self,
        request: NativeVoxelDensityReadRequest,
    ) -> Result<NativeVoxelCrossingResult, CsharpEngineServicesError> {
        let min = address(request.min);
        let size = [request.size_x, request.size_y, request.size_z];
        let world = self.session_mut(request.session)?.scene.voxel_world();
        let grid = world.grid();
        let mut crossings = Vec::new();
        for (coordinate, chunk) in world.resident_chunks() {
            let first = grid.chunk_origin_voxel(coordinate).to_array();
            let dims = chunk.dims().to_array();
            // The box within the chunk, empty when they are apart.
            let within = |axis: usize, end: i64| {
                (min[axis] + end - first[axis]).clamp(0, i64::from(dims[axis])) as u32
            };
            let from = std::array::from_fn(|axis| within(axis, 0));
            let to = std::array::from_fn(|axis| within(axis, i64::from(size[axis])));
            if (0..3).any(|axis| from[axis] == to[axis]) {
                continue;
            }
            chunk.edge_crossings_within(from, to, |local, axis, EdgeCrossing { at, normal }| {
                let cell = [local.x, local.y, local.z];
                let cell: [u32; 3] = std::array::from_fn(|axis| {
                    (first[axis] + i64::from(cell[axis]) - min[axis]) as u32
                });
                crossings.push(NativeVoxelBodyCrossing {
                    cell: NativeVoxelBodyCell {
                        x: cell[0],
                        y: cell[1],
                        z: cell[2],
                    },
                    axis: axis as u32,
                    at,
                    normal: NativeVec3 {
                        x: normal[0],
                        y: normal[1],
                        z: normal[2],
                    },
                });
            });
        }
        let result = NativeVoxelCrossingResult {
            crossings: crossings.as_ptr(),
            crossings_len: crossings.len(),
        };
        self.borrowed.hold(crossings);
        Ok(result)
    }

    fn find_loose_voxels(
        &mut self,
        request: &NativeVoxelLooseRequest,
    ) -> Result<NativeVoxelLooseResult, CsharpEngineServicesError> {
        let started = Instant::now();
        // SAFETY: the generated caller keeps the request's arrays for the call.
        let rows = unsafe {
            (
                borrowed_slice(request.cut, request.cut_len, "cut voxels")?,
                borrowed_slice(
                    request.cut_regions,
                    request.cut_regions_len,
                    "cut voxel regions",
                )?,
                borrowed_slice(
                    request.ground_regions,
                    request.ground_regions_len,
                    "ground voxel regions",
                )?,
                borrowed_slice(
                    request.ground_slots,
                    request.ground_slots_len,
                    "ground material slots",
                )?,
                borrowed_slice(
                    request.ignored_regions,
                    request.ignored_regions_len,
                    "ignored voxel regions",
                )?,
                borrowed_slice(
                    request.ignored_slots,
                    request.ignored_slots_len,
                    "ignored material slots",
                )?,
            )
        };
        let (cut, cut_regions, ground_regions, ground_slots, ignored_regions, ignored_slots) = rows;
        let regions = |rows: &[_]| rows.iter().map(scene_region).collect::<Vec<_>>();
        let slots = |rows: &[u32]| -> Vec<u16> {
            let slots = rows.iter();
            slots.filter_map(|slot| (*slot).try_into().ok()).collect()
        };
        let cut: Vec<_> = cut.iter().copied().map(address).collect();
        // A search for nothing waits for nothing.
        if !(cut.is_empty() && cut_regions.is_empty()) {
            self.settle_deferred(request.session)?;
        }
        let scene = &self.session_mut(request.session)?.scene;
        let found = scene.find_loose(&LooseSearch {
            cut: &cut,
            cut_regions: &regions(cut_regions),
            ground_regions: &regions(ground_regions),
            ground_slots: &slots(ground_slots),
            ignored_regions: &regions(ignored_regions),
            ignored_slots: &slots(ignored_slots),
            most_voxels: Some(request.most_voxels.into()).filter(|most| *most != 0),
        });
        let voxels: Vec<_> = found.voxels.into_iter().map(native_address).collect();
        let pieces: Vec<_> = (found.pieces.iter())
            .map(|piece| NativeVoxelLoosePiece {
                first: narrow(piece.first),
                count: narrow(piece.count),
                region: NativeVoxelBodySceneRegion {
                    min: native_address(piece.region.min.to_array()),
                    max: native_address(piece.region.max.to_array()),
                },
            })
            .collect();
        let result = NativeVoxelLooseResult {
            voxels: voxels.as_ptr(),
            voxels_len: voxels.len(),
            pieces: pieces.as_ptr(),
            pieces_len: pieces.len(),
            too_large_count: found.too_large,
            visited_count: found.visited,
            microseconds: started.elapsed().as_secs_f32() * 1e6,
        };
        self.borrowed.hold((voxels, pieces));
        Ok(result)
    }

    fn read_voxel(
        &mut self,
        request: NativeVoxelReadRequest,
    ) -> Result<NativeVoxelReadout, CsharpEngineServicesError> {
        let session = self.session_mut(request.session)?;
        let address = address(request.address);
        Ok(session
            .scene
            .material_voxel(address)
            .map(|voxel| NativeVoxelReadout {
                present: true,
                address: request.address,
                material_slot: u32::from(voxel.material_slot),
                state: u32::from(voxel.state),
            })
            .unwrap_or(NativeVoxelReadout {
                present: false,
                address: request.address,
                ..Default::default()
            }))
    }

    fn read_voxel_chunk(
        &mut self,
        request: NativeVoxelChunkReadRequest,
    ) -> Result<NativeVoxelChunkReadout, CsharpEngineServicesError> {
        let session = self.session_mut(request.session)?;
        Ok(VoxelChunkResidencyService::resident_chunk(
            session.scene.as_ref(),
            chunk_identity(request.chunk),
        )
        .map(native_chunk_readout)
        .unwrap_or(NativeVoxelChunkReadout {
            chunk: request.chunk,
            ..Default::default()
        }))
    }

    fn apply_voxel_edits(
        &mut self,
        request: &NativeVoxelEditTransaction,
    ) -> Result<NativeVoxelEditReceipt, CsharpEngineServicesError> {
        let edits = unsafe {
            crate::composition::borrowed_slice(request.edits, request.edits_len, "voxel edits")
        }?;
        let edits = edits
            .iter()
            .copied()
            .map(native_edit)
            .collect::<Result<Vec<_>, _>>()?;
        // SAFETY: the generated caller keeps the request's arrays for the call.
        let flight = unsafe {
            Flight::asked(
                request.debris,
                self.debris,
                request.debris_matters,
                request.debris_matters_len,
            )?
        };
        let Some(flight) = flight else {
            return self.apply_scene_edits(request.session, &edits);
        };
        // SAFETY: as above.
        let hits = unsafe {
            crate::composition::borrowed_slice(
                request.debris_hits,
                request.debris_hits_len,
                "voxel debris hits",
            )
        }?;
        let gone = cleared(&self.session_mut(request.session)?.scene, &edits, hits);
        let receipt = self.apply_scene_edits(request.session, &edits)?;
        let scene = &self.session_mut(request.session)?.scene;
        let grid = Grid {
            drawn: Drawn::Session(request.session),
            pose: engine_spatial::VoxelBodyPose::IDENTITY,
            cell_size: scene.voxel_size(),
            texture_origin: [0; 3],
        };
        let open = |cell| scene.material_voxel(cell).is_none();
        let thrown = flight.throw(grid, &gone, |_| [0.0; 3], open);
        self.thrown.extend(thrown);
        Ok(receipt)
    }

    /// Apply a batch of voxel edits to a session's scene, its collision and
    /// meshes included.
    pub(crate) fn apply_scene_edits(
        &mut self,
        session: NativeSpatialSessionHandle,
        edits: &[engine_spatial::VoxelEdit],
    ) -> Result<NativeVoxelEditReceipt, CsharpEngineServicesError> {
        self.apply_to_scene(
            session,
            |scene| match engine_spatial::VoxelEditService::apply(scene, edits) {
                Ok(receipt) => Ok(Some(native_edit_receipt(&receipt))),
                Err(VoxelEditApplyError::Rejected(VoxelEditRejection::NoChanges)) => Ok(None),
                Err(error) => Err(voxel_error("CSHARP_VOXEL_EDIT", error.to_string())),
            },
        )
    }

    /// As [`Self::apply_scene_edits`], for voxels on the scene's surface.
    pub(crate) fn apply_scene_surface(
        &mut self,
        session: NativeSpatialSessionHandle,
        edit: VoxelDensityEdit,
    ) -> Result<NativeVoxelEditReceipt, CsharpEngineServicesError> {
        self.apply_to_scene(session, |scene| {
            match VoxelDensityEditService::apply(scene, &[edit]) {
                Ok(receipt) => {
                    let native = native_density_receipt(scene, &receipt);
                    Ok(Some(NativeVoxelEditReceipt {
                        status: native.status,
                        revision_before: native.revision_before,
                        accepted_revision: native.accepted_revision,
                        solid_voxel_count: native.solid_voxel_count,
                        collision_revision: native.collision_revision,
                        mesh_revision: native.mesh_revision,
                        changed_voxels: native.changed_voxels,
                        changed_min: native.changed_min,
                        changed_max_inclusive: native.changed_max_inclusive,
                        dirty_chunk_count: native.dirty_chunk_count,
                        rebuilt_mesh_chunks: native.rebuilt_mesh_chunks,
                        reused_mesh_chunks: native.reused_mesh_chunks,
                        removed_mesh_chunks: native.removed_mesh_chunks,
                        ..Default::default()
                    }))
                }
                Err(VoxelDensityApplyError::Rejected(VoxelDensityRejection::NoChanges)) => Ok(None),
                Err(error) => Err(voxel_error("CSHARP_VOXEL_DENSITY_EDIT", error.to_string())),
            }
        })
    }

    /// Change a session's scene by an edit that says what it changed, `None`
    /// for nothing.
    fn apply_to_scene(
        &mut self,
        session: NativeSpatialSessionHandle,
        apply: impl FnOnce(
            &mut engine_spatial::VoxelCollisionScene,
        ) -> Result<Option<NativeVoxelEditReceipt>, CsharpEngineServicesError>,
    ) -> Result<NativeVoxelEditReceipt, CsharpEngineServicesError> {
        self.edit_scene_deferring(session, |session| {
            let started = Instant::now();
            session.settle();
            let settle_microseconds = microseconds_since(started);
            session.change_collision(|scene| match apply(scene) {
                Ok(Some(receipt)) => {
                    let address = |at: NativeVoxelAddress| [at.x, at.y, at.z];
                    let (min, max) = (receipt.changed_min, receipt.changed_max_inclusive);
                    let changed =
                        collision_reach(scene, voxel_box(scene, address(min), address(max)));
                    let update = scene.mesh_update();
                    let receipt = NativeVoxelEditReceipt {
                        mesh_microseconds: update.mesh_microseconds,
                        collider_microseconds: update.collider_microseconds,
                        settle_microseconds,
                        ..receipt
                    };
                    (Ok(receipt), vec![changed])
                }
                Ok(None) => {
                    let revision = scene.source_revision().raw();
                    let receipt = NativeVoxelEditReceipt {
                        status: NativeVoxelEditStatus::NoChanges,
                        revision_before: revision,
                        accepted_revision: revision,
                        settle_microseconds,
                        ..Default::default()
                    };
                    (Ok(receipt), Vec::new())
                }
                Err(error) => (Err(error), Vec::new()),
            })
        })?
    }

    fn apply_voxel_residency(
        &mut self,
        request: &NativeVoxelResidencyTransaction,
    ) -> Result<NativeVoxelResidencyReceipt, CsharpEngineServicesError> {
        let grid = self
            .session_mut(request.session)?
            .scene
            .voxel_world()
            .grid();
        let grid = (grid.id(), grid.chunk_dims());
        let started = Instant::now();
        let operations = translate_residency(request, grid)?;
        let translate_microseconds = microseconds_since(started);
        let timed = |mut receipt: NativeVoxelResidencyReceipt, settle_microseconds| {
            receipt.settle_microseconds = settle_microseconds;
            receipt.write_microseconds += translate_microseconds;
            receipt
        };
        if request.deferred {
            return self.edit_scene_deferring(request.session, |session| {
                // Earlier deferred changes still building build on; the
                // rebuilds install in order.
                let started = Instant::now();
                session.install_built();
                let settle_microseconds = microseconds_since(started);
                let applied = session.change_collision(|scene| {
                    // The colliders change when the rebuild installs.
                    match VoxelChunkResidencyService::apply_deferred(scene, operations) {
                        Ok((receipt, rebuild)) => {
                            let mut native = native_residency_receipt(&receipt);
                            native.mesh_microseconds = 0;
                            (Ok((native, Some(rebuild))), Vec::new())
                        }
                        Err(error) => (residency_refusal(scene, error), Vec::new()),
                    }
                });
                let (receipt, rebuild) = applied?;
                session.deferred.extend(rebuild);
                Ok(timed(receipt, settle_microseconds))
            })?;
        }
        self.edit_scene_deferring(request.session, |session| {
            let started = Instant::now();
            session.settle();
            let settle_microseconds = microseconds_since(started);
            session.change_collision(|scene| {
                match VoxelChunkResidencyService::apply(scene, &operations) {
                    Ok(receipt) => {
                        let changed = receipt
                            .admitted
                            .iter()
                            .chain(&receipt.replaced)
                            .chain(&receipt.evicted)
                            .map(|chunk| collision_reach(scene, chunk_box(scene, *chunk)))
                            .collect();
                        let mut native = native_residency_receipt(&receipt);
                        native.mesh_microseconds = scene.mesh_update().mesh_microseconds;
                        (Ok(timed(native, settle_microseconds)), changed)
                    }
                    Err(error) => (
                        residency_refusal(scene, error)
                            .map(|(receipt, _)| timed(receipt, settle_microseconds)),
                        Vec::new(),
                    ),
                }
            })
        })?
    }
}

/// A residency batch that changed nothing, an ordinary outcome with an empty
/// receipt, or the error of one the scene refused.
fn residency_refusal(
    scene: &engine_spatial::VoxelCollisionScene,
    error: VoxelChunkResidencyApplyError,
) -> Result<
    (
        NativeVoxelResidencyReceipt,
        Option<engine_spatial::DeferredChunkRebuild>,
    ),
    CsharpEngineServicesError,
> {
    match error {
        VoxelChunkResidencyApplyError::Rejected(VoxelChunkResidencyRejection::NoChanges {
            retained,
        }) => {
            let revision = scene.source_revision().raw();
            let projections = scene.projection_revisions();
            Ok((
                NativeVoxelResidencyReceipt {
                    revision_before: revision,
                    accepted_revision: revision,
                    retained_count: narrow(retained.len()),
                    resident_chunk_count: scene.resident_chunk_count() as u64,
                    resident_solid_voxel_count: scene.solid_voxel_count() as u64,
                    collision_revision: projections.collision().raw(),
                    mesh_revision: projections.mesh().raw(),
                    ..Default::default()
                },
                None,
            ))
        }
        error => Err(voxel_error("CSHARP_VOXEL_RESIDENCY", error.to_string())),
    }
}

/// World bounds of an inclusive voxel address range.
pub(crate) fn voxel_box(
    scene: &engine_spatial::VoxelCollisionScene,
    min: [i64; 3],
    max_inclusive: [i64; 3],
) -> ([f64; 3], [f64; 3]) {
    let grid = scene.voxel_world().grid();
    let min = grid.voxel_min_world(core_space::VoxelCoord::new(min[0], min[1], min[2]));
    let (_, max) = grid.voxel_bounds_world(core_space::VoxelCoord::new(
        max_inclusive[0],
        max_inclusive[1],
        max_inclusive[2],
    ));
    ([min.x, min.y, min.z], [max.x, max.y, max.z])
}

/// A changed box grown by the reach of a reconstructed surface: its
/// triangles move with the samples within two voxels of them.
pub(crate) fn collision_reach(
    scene: &engine_spatial::VoxelCollisionScene,
    (min, max): ([f64; 3], [f64; 3]),
) -> ([f64; 3], [f64; 3]) {
    if scene.mesh_options().all_greedy() {
        return (min, max);
    }
    let reach = 2.0 * scene.voxel_size();
    (
        min.map(|value| value - reach),
        max.map(|value| value + reach),
    )
}

fn surface_character(value: NativeSurfaceCharacter) -> SurfaceCharacter {
    SurfaceCharacter {
        placement: match value.placement {
            NativeVertexPlacement::Sharp => VertexPlacement::Sharp,
            NativeVertexPlacement::Smooth => VertexPlacement::Smooth,
            NativeVertexPlacement::Blocky => VertexPlacement::Blocky,
        },
        crease_angle_degrees: value.crease_angle_degrees,
        roughness: value.roughness,
    }
}

fn native_density_edit(
    edit: &NativeVoxelDensityEdit,
    densities: &[f32],
    materials: &[u32],
) -> Result<VoxelDensityEdit, CsharpEngineServicesError> {
    let invalid = |message: &str| voxel_error("CSHARP_VOXEL_DENSITY_EDIT", message);
    let span = |offset: u32, count: u32, len: usize| {
        let start = offset as usize;
        let end = start
            .checked_add(count as usize)
            .filter(|end| *end <= len)
            .ok_or_else(|| invalid("an edit's range exceeds the transaction's span"))?;
        Ok::<_, CsharpEngineServicesError>(start..end)
    };
    let material_slot =
        u16::try_from(edit.material_slot).map_err(|_| invalid("material slot exceeded u16"))?;
    Ok(match edit.kind {
        NativeVoxelDensityEditKind::Region => VoxelDensityEdit::Region {
            min: address(edit.min),
            size: [edit.size_x, edit.size_y, edit.size_z],
            densities: densities[span(edit.density_offset, edit.density_count, densities.len())?]
                .to_vec(),
            materials: materials[span(edit.material_offset, edit.material_count, materials.len())?]
                .iter()
                .map(|slot| u16::try_from(*slot).map_err(|_| invalid("material slot exceeded u16")))
                .collect::<Result<_, _>>()?,
        },
        NativeVoxelDensityEditKind::Brush => {
            let vector = |value: NativeVec3| [value.x, value.y, value.z].map(f64::from);
            VoxelDensityEdit::Brush {
                shape: match edit.shape {
                    NativeVoxelDensityShape::Sphere => VoxelDensityShape::Sphere {
                        center: vector(edit.center),
                        radius: f64::from(edit.radius),
                    },
                    NativeVoxelDensityShape::Box => VoxelDensityShape::Box {
                        min: vector(edit.box_min),
                        max: vector(edit.box_max),
                    },
                },
                operation: density_operation(edit.operation, edit.strength),
                material_slot,
            }
        }
    })
}

fn density_operation(
    operation: NativeVoxelDensityOperation,
    strength: f32,
) -> VoxelDensityOperation {
    match operation {
        NativeVoxelDensityOperation::Add => VoxelDensityOperation::Add,
        NativeVoxelDensityOperation::Subtract => VoxelDensityOperation::Subtract,
        NativeVoxelDensityOperation::Smooth => VoxelDensityOperation::Smooth { strength },
        NativeVoxelDensityOperation::Paint => VoxelDensityOperation::Paint,
    }
}

/// How far, in voxels, a stamp's distances reach either side of its surface:
/// past the brush margin they only decide inside from outside.
const STAMP_DISTANCE_LIMIT_VOXELS: f32 = 2.0 * engine_spatial::STAMP_MARGIN_VOXELS as f32;

/// An implicit field's value as a distance in voxels: divided by its
/// gradient's length (first-order distance to the surface), so a field that
/// grows faster or slower than distance places its surface as a brush would,
/// and clamped to the stamp's reach.
fn stamp_distance(value: f32, gradient: [f32; 3], voxel_size: f32) -> f32 {
    let slope =
        (gradient[0] * gradient[0] + gradient[1] * gradient[1] + gradient[2] * gradient[2]).sqrt();
    let distance = if slope.is_finite() && slope > f32::EPSILON {
        value / slope / voxel_size
    } else {
        value.signum() * STAMP_DISTANCE_LIMIT_VOXELS
    };
    if distance.is_finite() {
        distance.clamp(-STAMP_DISTANCE_LIMIT_VOXELS, STAMP_DISTANCE_LIMIT_VOXELS)
    } else {
        value.signum() * STAMP_DISTANCE_LIMIT_VOXELS
    }
}

fn native_density_receipt(
    scene: &engine_spatial::VoxelCollisionScene,
    receipt: &engine_spatial::VoxelDensityReceipt,
) -> NativeVoxelDensityReceipt {
    let revisions = scene.projection_revisions();
    NativeVoxelDensityReceipt {
        status: NativeVoxelEditStatus::Accepted,
        revision_before: receipt.revision_before.raw(),
        accepted_revision: receipt.accepted_revision.raw(),
        changed_voxels: narrow(receipt.changed_voxels),
        solidity_changes: narrow(receipt.solidity_changes),
        changed_min: native_address(receipt.changed_min),
        changed_max_inclusive: native_address(receipt.changed_max_inclusive),
        solid_voxel_count: receipt.solid_voxel_count as u64,
        collision_revision: revisions.collision().raw(),
        mesh_revision: revisions.mesh().raw(),
        dirty_chunk_count: narrow(receipt.dirty_mesh_chunks.len()),
        rebuilt_mesh_chunks: narrow(receipt.rebuilt_mesh_chunks),
        reused_mesh_chunks: narrow(receipt.reused_mesh_chunks),
        removed_mesh_chunks: narrow(receipt.removed_mesh_chunks),
        mesh_microseconds: receipt.mesh_microseconds,
        hermite_normals: narrow(receipt.hermite_normals),
    }
}

/// World bounds of one voxel chunk.
pub(crate) fn chunk_box(
    scene: &engine_spatial::VoxelCollisionScene,
    chunk: engine_spatial::VoxelChunkIdentity,
) -> ([f64; 3], [f64; 3]) {
    let size = i64::from(scene.chunk_size());
    let min = [chunk.x * size, chunk.y * size, chunk.z * size];
    voxel_box(scene, min, min.map(|value| value + size - 1))
}

fn native_edit(value: NativeVoxelEdit) -> Result<VoxelEdit, CsharpEngineServicesError> {
    let native_address_value = value.address;
    match value.kind {
        NativeVoxelEditKind::Set => Ok(VoxelEdit::SetState {
            state: u16::try_from(value.state)
                .map_err(|_| voxel_error("CSHARP_VOXEL_STATE", "state exceeded u16"))?,
            address: address(native_address_value),
            material_slot: u16::try_from(value.material_slot)
                .map_err(|_| voxel_error("CSHARP_VOXEL_EDIT", "material slot exceeded u16"))?,
        }),
        NativeVoxelEditKind::Clear => Ok(VoxelEdit::Clear {
            address: address(native_address_value),
        }),
    }
}

/// What a game hands in of an operation's chunk.
struct AdmittedVoxels<'a> {
    slots: &'a [u32],
    states: &'a [u32],
    densities: &'a [f32],
    crossings: &'a [NativeVoxelBodyCrossing],
}

impl AdmittedVoxels<'_> {
    /// The cells of the chunk, straight from the game's arrays.
    fn cells(
        &self,
        (grid, dims): (GridId, ChunkDims),
    ) -> Result<VoxelChunk, CsharpEngineServicesError> {
        let refused = |why: &str| voxel_error("CSHARP_VOXEL_RESIDENCY", why);
        let mut chunk = VoxelChunk::from_slots(grid, dims, self.slots, self.states)
            .map_err(|error| refused(&error.to_string()))?;
        if !self.densities.is_empty() {
            chunk
                .set_densities(Some(self.densities))
                .map_err(|error| refused(&error.to_string()))?;
        }
        for crossing in self.crossings {
            let NativeVoxelBodyCell { x, y, z } = crossing.cell;
            // A cell or axis past the chunk's would be another edge's.
            chunk
                .set_edge_crossing(
                    LocalVoxelCoord::new(x, y, z),
                    crossing.axis as usize,
                    Some(EdgeCrossing {
                        at: crossing.at,
                        normal: [crossing.normal.x, crossing.normal.y, crossing.normal.z],
                    }),
                )
                .map_err(|_| refused("a crossing's cell is in its chunk and its axis 0, 1 or 2"))?;
        }
        Ok(chunk)
    }
}

fn native_edit_receipt(receipt: &engine_spatial::VoxelEditReceipt) -> NativeVoxelEditReceipt {
    NativeVoxelEditReceipt {
        revision_before: receipt.revision_before.raw(),
        accepted_revision: receipt.accepted_revision.raw(),
        solid_voxel_count: receipt.solid_voxel_count as u64,
        collision_revision: receipt.projections.collision().raw(),
        mesh_revision: receipt.projections.mesh().raw(),
        changed_voxels: narrow(receipt.fact.changed_voxels),
        changed_min: native_address(receipt.fact.changed_min),
        changed_max_inclusive: native_address(receipt.fact.changed_max_inclusive),
        dirty_chunk_count: narrow(receipt.dirty_mesh_chunks.len()),
        rebuilt_mesh_chunks: narrow(receipt.rebuilt_mesh_chunks),
        reused_mesh_chunks: narrow(receipt.reused_mesh_chunks),
        removed_mesh_chunks: narrow(receipt.removed_mesh_chunks),
        status: NativeVoxelEditStatus::Accepted,
        ..Default::default()
    }
}

fn microseconds_since(started: Instant) -> u64 {
    started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64
}

fn native_residency_receipt(
    receipt: &engine_spatial::VoxelChunkResidencyReceipt,
) -> NativeVoxelResidencyReceipt {
    NativeVoxelResidencyReceipt {
        settle_microseconds: 0,
        write_microseconds: receipt.write_microseconds,
        rebuild_microseconds: receipt.rebuild_microseconds,
        revision_before: receipt.revision_before.raw(),
        accepted_revision: receipt.accepted_revision.raw(),
        admitted_count: narrow(receipt.admitted.len()),
        replaced_count: narrow(receipt.replaced.len()),
        evicted_count: narrow(receipt.evicted.len()),
        retained_count: narrow(receipt.retained.len()),
        resident_chunk_count: receipt.resident_chunk_count as u64,
        resident_solid_voxel_count: receipt.resident_solid_voxel_count as u64,
        collision_revision: receipt.projections.collision().raw(),
        mesh_revision: receipt.projections.mesh().raw(),
        dirty_chunk_count: narrow(receipt.dirty_chunks.len()),
        rebuilt_mesh_chunks: narrow(receipt.rebuilt_mesh_chunks),
        reused_mesh_chunks: narrow(receipt.reused_mesh_chunks),
        removed_mesh_chunks: narrow(receipt.removed_mesh_chunks),
        mesh_microseconds: 0,
    }
}

fn native_chunk_readout(chunk: engine_spatial::ResidentVoxelChunk) -> NativeVoxelChunkReadout {
    NativeVoxelChunkReadout {
        present: true,
        chunk: native_chunk(chunk.chunk.to_array()),
    }
}

fn native_address(value: [i64; 3]) -> NativeVoxelAddress {
    NativeVoxelAddress {
        x: value[0],
        y: value[1],
        z: value[2],
    }
}

fn native_chunk(value: [i64; 3]) -> NativeVoxelChunkIdentity {
    NativeVoxelChunkIdentity {
        x: value[0],
        y: value[1],
        z: value[2],
    }
}

fn address(value: NativeVoxelAddress) -> [i64; 3] {
    [value.x, value.y, value.z]
}

fn scene_region(value: &NativeVoxelBodySceneRegion) -> VoxelRegion {
    let corner = |[x, y, z]: [i64; 3]| VoxelCoord::new(x, y, z);
    VoxelRegion::new(corner(address(value.min)), corner(address(value.max)))
}

fn chunk_identity(value: NativeVoxelChunkIdentity) -> VoxelChunkIdentity {
    VoxelChunkIdentity::new(value.x, value.y, value.z)
}

fn narrow(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

fn voxel_error(code: &'static str, detail: impl Into<String>) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new(code, detail)
}

unsafe extern "C" fn read_scene(
    context: *mut c_void,
    request: NativeVoxelSceneReadRequest,
    output: *mut NativeVoxelSceneReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.read_voxel_scene(request),
    )
}

unsafe extern "C" fn read(
    context: *mut c_void,
    request: NativeVoxelReadRequest,
    output: *mut NativeVoxelReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.read_voxel(request),
    )
}

unsafe extern "C" fn read_chunk(
    context: *mut c_void,
    request: NativeVoxelChunkReadRequest,
    output: *mut NativeVoxelChunkReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.read_voxel_chunk(request),
    )
}

unsafe extern "C" fn configure_material_collision(
    context: *mut c_void,
    request: *const NativeVoxelMaterialCollisionRequest,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        receipt,
        |bridge: &mut RuntimeSpatialBridge| {
            let request = &*request;
            let materials = borrowed_slice(
                request.materials,
                request.materials_len,
                "voxel material collision declarations",
            )?;
            // A repeated slot takes its last declaration.
            let mut excluded = std::collections::BTreeSet::new();
            for material in materials {
                let slot = u16::try_from(material.material_slot).map_err(|_| {
                    voxel_error(
                        "CSHARP_VOXEL_MATERIAL_COLLISION",
                        "material slot must be in 0..=65535",
                    )
                })?;
                if material.collidable {
                    excluded.remove(&slot);
                } else {
                    excluded.insert(slot);
                }
            }
            bridge.edit_scene(request.session, |session| {
                Arc::make_mut(&mut session.scene).set_noncollidable_materials(excluded);
            })
        },
    )
}

unsafe extern "C" fn configure_material_occlusion(
    context: *mut c_void,
    request: *const NativeVoxelMaterialOcclusionRequest,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        receipt,
        |bridge: &mut RuntimeSpatialBridge| {
            let request = &*request;
            let materials = borrowed_slice(
                request.materials,
                request.materials_len,
                "voxel material occlusion declarations",
            )?;
            // A repeated slot takes its last declaration.
            let mut non_occluding = std::collections::BTreeSet::new();
            for material in materials {
                let slot = u16::try_from(material.material_slot).map_err(|_| {
                    voxel_error(
                        "CSHARP_VOXEL_MATERIAL_OCCLUSION",
                        "material slot must be in 0..=65535",
                    )
                })?;
                if material.occludes {
                    non_occluding.remove(&slot);
                } else {
                    non_occluding.insert(slot);
                }
            }
            let options = SurfaceMeshOptions {
                non_occluding,
                ..bridge
                    .session_mut(request.session)?
                    .scene
                    .mesh_options()
                    .clone()
            };
            bridge
                .edit_scene(request.session, |session| {
                    Arc::make_mut(&mut session.scene).set_mesh_options(options)
                })?
                .map_err(|error| voxel_error("CSHARP_VOXEL_MATERIAL_OCCLUSION", error.to_string()))
        },
    )
}

unsafe extern "C" fn apply_edits(
    context: *mut c_void,
    request: *const NativeVoxelEditTransaction,
    output: *mut NativeVoxelEditReceipt,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        receipt,
        |bridge: &mut RuntimeSpatialBridge| bridge.apply_voxel_edits(&*request),
    )
}

unsafe extern "C" fn apply_residency(
    context: *mut c_void,
    request: *const NativeVoxelResidencyTransaction,
    output: *mut NativeVoxelResidencyReceipt,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        receipt,
        |bridge: &mut RuntimeSpatialBridge| {
            let started = Instant::now();
            let result = bridge.apply_voxel_residency(&*request);
            let duration_us = started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
            bridge.record_voxel_residency_attribution(duration_us);
            result
        },
    )
}

pub(crate) fn api(bridge: &mut RuntimeSpatialBridge) -> NativeVoxelApi {
    NativeVoxelApi {
        context: (bridge as *mut RuntimeSpatialBridge).cast(),
        configure_material_collision,
        configure_material_occlusion,
        read_scene,
        read,
        sample_direct_lighting,
        read_chunk,
        apply_edits,
        apply_residency,
        configure_material_surfaces,
        apply_density_edits,
        read_densities,
        read_crossings,
        configure_terrain_layers,
        configure_vertex_occlusion,
        stamp_implicit,
        find_loose,
        configure_debris,
    }
}

unsafe extern "C" fn stamp_implicit(
    context: *mut c_void,
    request: *const NativeVoxelImplicitStampRequest,
    output: *mut NativeVoxelDensityReceipt,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        receipt,
        |bridge: &mut RuntimeSpatialBridge| bridge.stamp_voxel_implicit(&*request),
    )
}

unsafe extern "C" fn configure_debris(
    context: *mut c_void,
    settings: *const NativeVoxelDebrisSettings,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        receipt,
        |bridge: &mut RuntimeSpatialBridge| {
            bridge.debris = *settings;
            Ok::<_, CsharpEngineServicesError>(())
        },
    )
}

unsafe extern "C" fn configure_vertex_occlusion(
    context: *mut c_void,
    request: *const NativeVoxelVertexOcclusionRequest,
    output: *mut NativeVoxelSceneReadout,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        receipt,
        |bridge: &mut RuntimeSpatialBridge| bridge.configure_voxel_vertex_occlusion(&*request),
    )
}

unsafe extern "C" fn configure_material_surfaces(
    context: *mut c_void,
    request: *const NativeVoxelMaterialSurfaceRequest,
    output: *mut NativeVoxelSceneReadout,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        receipt,
        |bridge: &mut RuntimeSpatialBridge| bridge.configure_voxel_material_surfaces(&*request),
    )
}

unsafe extern "C" fn configure_terrain_layers(
    context: *mut c_void,
    request: *const NativeVoxelTerrainLayerRequest,
    output: *mut NativeVoxelSceneReadout,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        receipt,
        |bridge: &mut RuntimeSpatialBridge| bridge.configure_voxel_terrain_layers(&*request),
    )
}

unsafe extern "C" fn apply_density_edits(
    context: *mut c_void,
    request: *const NativeVoxelDensityTransaction,
    output: *mut NativeVoxelDensityReceipt,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        receipt,
        |bridge: &mut RuntimeSpatialBridge| bridge.apply_voxel_density_edits(&*request),
    )
}

unsafe extern "C" fn read_densities(
    context: *mut c_void,
    request: NativeVoxelDensityReadRequest,
    output: *mut NativeVoxelDensityResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.read_voxel_densities(request),
    )
}

unsafe extern "C" fn read_crossings(
    context: *mut c_void,
    request: NativeVoxelDensityReadRequest,
    output: *mut NativeVoxelCrossingResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.read_voxel_crossings(request),
    )
}

unsafe extern "C" fn find_loose(
    context: *mut c_void,
    request: *const NativeVoxelLooseRequest,
    output: *mut NativeVoxelLooseResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.find_loose_voxels(unsafe { &*request }),
    )
}

/// Residency operations a helping thread is asked in for: reading the cells of
/// one of 32³ takes under a tenth of a millisecond.
const OPERATIONS_PER_THREAD: usize = 2;

fn translate_residency(
    request: &NativeVoxelResidencyTransaction,
    grid: (GridId, ChunkDims),
) -> Result<Vec<VoxelChunkResidencyOperation>, CsharpEngineServicesError> {
    let operations = unsafe {
        crate::composition::borrowed_slice(
            request.operations,
            request.operations_len,
            "voxel residency operations",
        )
    }?;
    let material_slots = unsafe {
        crate::composition::borrowed_slice(
            request.material_slots,
            request.material_slots_len,
            "voxel residency material slots",
        )
    }?;
    let states = unsafe {
        crate::composition::borrowed_slice(request.states, request.states_len, "voxel states")
    }?;
    let densities = unsafe {
        crate::composition::borrowed_slice(
            request.densities,
            request.densities_len,
            "voxel residency densities",
        )
    }?;
    let crossings = unsafe {
        crate::composition::borrowed_slice(
            request.crossings,
            request.crossings_len,
            "voxel residency crossings",
        )
    }?;
    let own = unsafe {
        crate::composition::borrowed_slice(request.cells, request.cells_len, "voxel chunks' cells")
    }?;
    let refused = |why: &str| voxel_error("CSHARP_VOXEL_RESIDENCY", why);
    // Crash guards: each operation slices its states at its material range, and
    // has its own cells at its own place.
    if !states.is_empty() && states.len() != material_slots.len() {
        return Err(voxel_error(
            "CSHARP_VOXEL_STATE",
            "states must be empty or match material slots",
        ));
    }
    if !own.is_empty() && own.len() != operations.len() {
        return Err(refused("cells must be empty or one for each operation"));
    }
    fn range<T>(all: &[T], offset: u32, count: u32) -> Option<&[T]> {
        all.get(offset as usize..)?.get(..count as usize)
    }
    let admitted = |index: usize, operation: &NativeVoxelResidencyOperation| {
        let crossings = range(
            crossings,
            operation.crossing_offset,
            operation.crossing_count,
        )
        .ok_or_else(|| refused("crossing range exceeded the transaction span"))?;
        if let Some(own) = own.get(index) {
            return Ok(AdmittedVoxels {
                slots: unsafe {
                    crate::composition::borrowed_slice(
                        own.material_slots,
                        own.material_slots_len,
                        "a voxel chunk's material slots",
                    )
                }?,
                states: unsafe {
                    crate::composition::borrowed_slice(
                        own.states,
                        own.states_len,
                        "a voxel chunk's states",
                    )
                }?,
                densities: unsafe {
                    crate::composition::borrowed_slice(
                        own.densities,
                        own.densities_len,
                        "a voxel chunk's densities",
                    )
                }?,
                crossings,
            });
        }
        let (offset, count) = (operation.material_offset, operation.material_count);
        Ok(AdmittedVoxels {
            slots: range(material_slots, offset, count)
                .ok_or_else(|| refused("material range exceeded the transaction span"))?,
            states: range(states, offset, count).unwrap_or_default(),
            densities: match operation.density_count {
                0 => &[],
                count => range(densities, operation.density_offset, count)
                    .ok_or_else(|| refused("density range exceeded the transaction span"))?,
            },
            crossings,
        })
    };
    let chunks = operations
        .iter()
        .enumerate()
        .map(|(index, operation)| {
            let voxels = match operation.kind {
                NativeVoxelResidencyOperationKind::Admit
                | NativeVoxelResidencyOperationKind::Replace => Some(admitted(index, operation)?),
                NativeVoxelResidencyOperationKind::Evict => None,
            };
            Ok((chunk_identity(operation.chunk), voxels))
        })
        .collect::<Result<Vec<_>, CsharpEngineServicesError>>()?;
    // A chunk's cells are independent of the others'.
    let helpers = (chunks.len() / OPERATIONS_PER_THREAD).saturating_sub(1);
    let translated = core_threads::share(helpers, &chunks, |(chunk, voxels)| {
        let chunk = *chunk;
        Ok(match voxels {
            Some(voxels) => VoxelChunkResidencyOperation::Put {
                chunk,
                cells: Arc::new(voxels.cells(grid)?),
            },
            None => VoxelChunkResidencyOperation::Evict { chunk },
        })
    });
    translated.into_iter().collect()
}

unsafe extern "C" fn sample_direct_lighting(
    context: *mut c_void,
    request: *const NativeVoxelLightSampleRequest,
    output: *mut NativeVoxelLightSample,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        error,
        |bridge: &mut RuntimeSpatialBridge| {
            let request = &*request;
            let offset = [request.offset.x, request.offset.y, request.offset.z];
            let normal = [request.normal.x, request.normal.y, request.normal.z].map(f64::from);
            if !offset.iter().all(|v| v.is_finite())
                || !normal.iter().all(|v| v.is_finite())
                || !request.directional_distance.is_finite()
                || request.directional_distance <= 0.0
            {
                return Err(voxel_error(
                "CSHARP_VOXEL_LIGHT_SAMPLE",
                "sample coordinates and directional horizon must be finite and horizon positive",
            ));
            }
            let normal = crate::spatial::unit_normal(normal);
            let input = borrowed_slice(
                request.lights,
                request.lights_len,
                "voxel light descriptors",
            )?;
            let (lights, perceived) = crate::spatial::lights(input)?;
            let session = bridge.session_mut(request.session)?;
            let scene = &session.scene;
            let address = address(request.address);
            let origin = scene.world_origin().cell();
            let position = std::array::from_fn(|i| {
                (address[i] as f64 + f64::from(offset[i])) * scene.voxel_size() - origin[i] as f64
            });
            let sample = render_model::sample_direct_lighting(
                position,
                normal,
                f64::from(request.directional_distance),
                &lights,
                |direction, distance| scene.raycast_world(position, direction, distance).is_some(),
            );
            let [r, g, b] = sample.irradiance;
            let value = NativeVoxelLightSample {
                irradiance: NativeVec3 { x: r, y: g, z: b },
                luminance: crate::spatial::luminance(sample.irradiance),
                contributing_lights: sample.contributing_lights,
                occluded_lights: sample.occluded_lights,
                source_revision: scene.source_revision().raw(),
                collision_revision: scene.projection_revisions().collision().raw(),
                static_collision_revision: scene.static_mesh_collision_revision(),
                rebase_revision: scene.rebase_revision(),
            };
            if let Some(perceived) = perceived {
                bridge
                    .request_warnings
                    .warn("CSHARP_LIGHT_DESCRIPTOR", || perceived);
            }
            Ok(value)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composition::ABI_OK;

    fn create_session(bridge: &mut RuntimeSpatialBridge) -> NativeSpatialSessionHandle {
        let spatial = crate::spatial::api(bridge);
        let mut session = NativeSpatialSessionHandle::default();
        assert_eq!(
            unsafe {
                (spatial.create_session)(
                    spatial.context,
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
        session
    }

    #[test]
    fn material_collision_configuration_survives_edits_and_can_change_later() {
        let mut bridge = RuntimeSpatialBridge::new();
        let session = create_session(&mut bridge);
        let api = api(&mut bridge);
        let materials = [NativeVoxelMaterialCollision {
            material_slot: 11,
            collidable: false,
        }];
        let request = NativeVoxelMaterialCollisionRequest {
            session,
            materials: materials.as_ptr(),
            materials_len: materials.len(),
        };
        let mut receipt: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe { (api.configure_material_collision)(api.context, &request, &mut receipt) },
            ABI_OK
        );
        let edits = [
            NativeVoxelEdit {
                kind: NativeVoxelEditKind::Set,
                address: NativeVoxelAddress { x: 0, y: 0, z: 0 },
                material_slot: 1,
                state: 0,
            },
            NativeVoxelEdit {
                kind: NativeVoxelEditKind::Set,
                address: NativeVoxelAddress { x: 0, y: 1, z: 0 },
                material_slot: 11,
                state: 0,
            },
        ];
        bridge
            .apply_voxel_edits(&NativeVoxelEditTransaction {
                session,
                edits: edits.as_ptr(),
                edits_len: edits.len(),
                ..Default::default()
            })
            .unwrap();
        let scene = &bridge.session_mut(session).unwrap().scene;
        assert_eq!(scene.material_voxels().len(), 2);
        assert_eq!(
            scene
                .raycast([0.5, 3.0, 0.5], [0.0, -1.0, 0.0], 5.0)
                .unwrap()
                .voxel,
            [0, 0, 0]
        );
        // Collision can be reconfigured after edits: slot 11 now collides,
        // its last declaration in the call.
        let collidable = [false, true].map(|collidable| NativeVoxelMaterialCollision {
            material_slot: 11,
            collidable,
        });
        let request = NativeVoxelMaterialCollisionRequest {
            session,
            materials: collidable.as_ptr(),
            materials_len: collidable.len(),
        };
        assert_eq!(
            unsafe { (api.configure_material_collision)(api.context, &request, &mut receipt) },
            ABI_OK
        );
        let scene = &bridge.session_mut(session).unwrap().scene;
        assert!(scene.noncollidable_materials().is_empty());
        assert_eq!(
            scene
                .raycast([0.5, 3.0, 0.5], [0.0, -1.0, 0.0], 5.0)
                .unwrap()
                .voxel,
            [0, 1, 0]
        );
    }

    #[test]
    fn material_occlusion_shows_the_bed_under_water_through_edits() {
        let mut bridge = RuntimeSpatialBridge::new();
        let session = create_session(&mut bridge);
        let api = api(&mut bridge);
        let mut receipt: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        let mut configure = |bridge: &mut RuntimeSpatialBridge, occludes| {
            let materials = [NativeVoxelMaterialOcclusion {
                material_slot: 11,
                occludes,
            }];
            let request = NativeVoxelMaterialOcclusionRequest {
                session,
                materials: materials.as_ptr(),
                materials_len: materials.len(),
            };
            assert_eq!(
                unsafe { (api.configure_material_occlusion)(api.context, &request, &mut receipt) },
                ABI_OK
            );
            bridge
                .session_mut(session)
                .unwrap()
                .scene
                .mesh_chunks()
                .map(|chunk| chunk.quads)
                .sum::<u32>()
        };
        let edit = |bridge: &mut RuntimeSpatialBridge, x, y, material_slot| {
            let edits = [set(NativeVoxelAddress { x, y, z: 0 }, material_slot)];
            bridge
                .apply_voxel_edits(&NativeVoxelEditTransaction {
                    session,
                    edits: edits.as_ptr(),
                    edits_len: edits.len(),
                    ..Default::default()
                })
                .unwrap();
            bridge
                .session_mut(session)
                .unwrap()
                .scene
                .mesh_chunks()
                .map(|chunk| chunk.quads)
                .sum::<u32>()
        };
        // Stone under two water voxels: five stone and five water quads,
        // the stone top hidden.
        edit(&mut bridge, 0, 0, 1);
        edit(&mut bridge, 0, 1, 11);
        assert_eq!(edit(&mut bridge, 0, 2, 11), 10);
        // Declared non-occluding, the water shows the stone top but still
        // hides its own inner face and draws nothing against the stone.
        assert_eq!(configure(&mut bridge, false), 11);
        // The declaration survives later edits.
        assert_eq!(edit(&mut bridge, 0, 3, 11), 11);
        assert_eq!(configure(&mut bridge, true), 10);
    }

    #[test]
    fn terrain_layers_weigh_reconstructed_vertices_and_leave_geometry() {
        let mut bridge = RuntimeSpatialBridge::new();
        let session = create_session(&mut bridge);
        let api = api(&mut bridge);
        // Sand (1) then rock (2) across a 16 x 2 x 16 floor, dual contoured.
        let floor: Vec<_> = (0..16)
            .flat_map(|x| (0..16).flat_map(move |z| (0..2).map(move |y| (x, y, z))))
            .map(|(x, y, z)| set(NativeVoxelAddress { x, y, z }, if x < 8 { 1 } else { 2 }))
            .collect();
        bridge
            .apply_voxel_edits(&NativeVoxelEditTransaction {
                session,
                edits: floor.as_ptr(),
                edits_len: floor.len(),
                ..Default::default()
            })
            .unwrap();
        let mut readout = NativeVoxelSceneReadout::default();
        let mut receipt: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                (api.configure_material_surfaces)(
                    api.context,
                    &NativeVoxelMaterialSurfaceRequest {
                        session,
                        mode: NativeVoxelSurfaceMode::DualContouring,
                        materials: std::ptr::null(),
                        materials_len: 0,
                    },
                    &mut readout,
                    &mut receipt,
                )
            },
            ABI_OK
        );
        let meshes = |bridge: &mut RuntimeSpatialBridge| {
            bridge
                .session_mut(session)
                .unwrap()
                .scene
                .mesh_chunks()
                .cloned()
                .collect::<Vec<_>>()
        };
        let plain = meshes(&mut bridge);
        let configure_mapped = |slots: &[u32], layers: &[u32], transition_cells: u32| {
            let mut receipt: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
            unsafe {
                (api.configure_terrain_layers)(
                    api.context,
                    &NativeVoxelTerrainLayerRequest {
                        session,
                        slots: slots.as_ptr(),
                        slots_len: slots.len(),
                        transition_cells,
                        layers: layers.as_ptr(),
                        layers_len: layers.len(),
                    },
                    &mut NativeVoxelSceneReadout::default(),
                    &mut receipt,
                )
            }
        };
        let configure =
            |slots: &[u32], transition_cells: u32| configure_mapped(slots, &[], transition_cells);
        // Malformed sets and a transition as long as the 8-voxel chunk are
        // refused, leaving the meshes as they were.
        for (slots, cells) in [
            ((1..=33).collect(), 1),
            (vec![1, 1], 1),
            (vec![1, 2], 0),
            (vec![1, 2], 7),
            (vec![70_000], 1),
        ] {
            assert_eq!(configure(&slots, cells), 0, "{slots:?} {cells}");
        }
        // So are duplicate or conflicting slot mappings, a layer past 31, a
        // layer count that does not match the slots, and too many slots.
        let many: Vec<u32> = (1..=65).collect();
        for (slots, layers) in [
            (vec![1, 2, 1], vec![0, 1, 0]),
            (vec![1, 2, 1], vec![0, 1, 1]),
            (vec![1, 2], vec![0, 32]),
            (vec![1, 2], vec![0, 256]),
            (vec![1, 2], vec![0]),
            (vec![], vec![0]),
            (many.clone(), vec![0; many.len()]),
        ] {
            assert_eq!(
                configure_mapped(&slots, &layers, 1),
                0,
                "{slots:?} {layers:?}"
            );
        }
        assert_eq!(meshes(&mut bridge), plain);
        assert_eq!(configure(&[1, 2], 2), ABI_OK);
        let layered = meshes(&mut bridge);
        for (plain, layered) in plain.iter().zip(&layered) {
            assert_eq!(plain.triangles().positions, layered.triangles().positions);
            assert_eq!(plain.triangles().indices, layered.triangles().indices);
            assert_eq!(plain.groups, layered.groups);
            assert_eq!(
                layered.layer_weights.len(),
                layered.vertices as usize * render_model::LAYER_WEIGHTS_PER_VERTEX
            );
        }
        assert!(layered
            .iter()
            .filter(|chunk| *chunk.layer_palette == [0, 1])
            .flat_map(|chunk| chunk
                .layer_weights
                .chunks(render_model::LAYER_WEIGHTS_PER_VERTEX))
            .any(|weights| weights[0] > 0 && weights[1] > 0));
        // Sand and an unused slot 3 mapped onto layer 1, rock onto layer 3:
        // the same blend lands on layers 1 and 3, the chunks' palettes naming
        // them in place of 0 and 1, geometry still unchanged.
        assert_eq!(configure_mapped(&[1, 3, 2], &[1, 1, 3], 2), ABI_OK);
        let mapped = meshes(&mut bridge);
        for (layered, mapped) in layered.iter().zip(&mapped) {
            assert_eq!(layered.triangles().positions, mapped.triangles().positions);
            assert_eq!(layered.groups, mapped.groups);
            assert_eq!(layered.layer_weights, mapped.layer_weights);
            let renamed: Vec<u8> = layered
                .layer_palette
                .iter()
                .map(|layer| [1, 3][usize::from(*layer)])
                .collect();
            assert_eq!(*mapped.layer_palette, renamed);
        }
        // No slots removes the weights.
        assert_eq!(configure(&[], 0), ABI_OK);
        assert_eq!(meshes(&mut bridge), plain);
    }

    #[test]
    fn material_surfaces_and_density_edits_reshape_what_collision_meets() {
        let mut bridge = RuntimeSpatialBridge::new();
        let session = create_session(&mut bridge);
        let api = api(&mut bridge);
        // A 16 x 2 x 16 stone floor.
        let floor: Vec<_> = (0..16)
            .flat_map(|x| (0..16).flat_map(move |z| (0..2).map(move |y| (x, y, z))))
            .map(|(x, y, z)| set(NativeVoxelAddress { x, y, z }, 1))
            .collect();
        bridge
            .apply_voxel_edits(&NativeVoxelEditTransaction {
                session,
                edits: floor.as_ptr(),
                edits_len: floor.len(),
                ..Default::default()
            })
            .unwrap();
        let surfaces = [NativeVoxelMaterialSurface {
            material_slot: 1,
            mode: NativeVoxelSurfaceMode::DualContouring,
            character: NativeSurfaceCharacter {
                placement: NativeVertexPlacement::Smooth,
                crease_angle_degrees: 180.0,
                roughness: 0.0,
            },
        }];
        let mut readout = NativeVoxelSceneReadout::default();
        let mut receipt: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                (api.configure_material_surfaces)(
                    api.context,
                    &NativeVoxelMaterialSurfaceRequest {
                        session,
                        mode: NativeVoxelSurfaceMode::GreedyCubes,
                        materials: surfaces.as_ptr(),
                        materials_len: surfaces.len(),
                    },
                    &mut readout,
                    &mut receipt,
                )
            },
            ABI_OK
        );
        assert_eq!(readout.solid_voxel_count, 16 * 16 * 2);
        // Blast a crater; collision follows its drawn floor.
        let edits = [NativeVoxelDensityEdit {
            kind: NativeVoxelDensityEditKind::Brush,
            shape: NativeVoxelDensityShape::Sphere,
            operation: NativeVoxelDensityOperation::Subtract,
            center: NativeVec3 {
                x: 8.0,
                y: 2.0,
                z: 8.0,
            },
            radius: 1.5,
            material_slot: 1,
            ..Default::default()
        }];
        let mut density = NativeVoxelDensityReceipt::default();
        assert_eq!(
            unsafe {
                (api.apply_density_edits)(
                    api.context,
                    &NativeVoxelDensityTransaction {
                        session,
                        edits: edits.as_ptr(),
                        edits_len: edits.len(),
                        densities: std::ptr::null(),
                        densities_len: 0,
                        materials: std::ptr::null(),
                        materials_len: 0,
                    },
                    &mut density,
                    &mut receipt,
                )
            },
            ABI_OK
        );
        assert_eq!(density.status, NativeVoxelEditStatus::Accepted);
        assert!(density.solidity_changes > 0);
        assert!(density.mesh_microseconds > 0);
        let scene = &bridge.session_mut(session).unwrap().scene;
        let floor = scene
            .raycast([8.0, 5.0, 8.0], [0.0, -1.0, 0.0], 10.0)
            .unwrap();
        assert!(
            floor.point[1] < 1.2 && floor.point[1] > 0.0,
            "crater floor {:?}",
            floor.point
        );
        let mut samples = unsafe { std::mem::zeroed::<NativeVoxelDensityResult>() };
        assert_eq!(
            unsafe {
                (api.read_densities)(
                    api.context,
                    NativeVoxelDensityReadRequest {
                        session,
                        min: NativeVoxelAddress { x: 7, y: 1, z: 8 },
                        size_x: 2,
                        size_y: 1,
                        size_z: 1,
                    },
                    &mut samples,
                    &mut receipt,
                )
            },
            ABI_OK
        );
        let samples = unsafe { std::slice::from_raw_parts(samples.samples, samples.samples_len) };
        assert_eq!(samples.len(), 2);
        assert!(samples.iter().all(|sample| sample.resident));
        assert!(samples[1].density >= 0.0 && samples[1].material_slot == 0);
    }

    /// A dual-contoured 16 x 4 x 16 stone floor.
    fn dual_contoured_floor(bridge: &mut RuntimeSpatialBridge) -> NativeSpatialSessionHandle {
        let spatial = crate::spatial::api(bridge);
        let mut session = NativeSpatialSessionHandle::default();
        assert_eq!(
            unsafe {
                (spatial.create_session)(
                    spatial.context,
                    NativeSpatialSessionConfig {
                        collision_voxel_size: 1.0,
                        collision_chunk_size: 8,
                        voxel_surface_mode: NativeVoxelSurfaceMode::DualContouring,
                    },
                    &mut session,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let floor: Vec<_> = (0..16)
            .flat_map(|x| (0..16).flat_map(move |z| (0..4).map(move |y| (x, y, z))))
            .map(|(x, y, z)| set(NativeVoxelAddress { x, y, z }, 1))
            .collect();
        bridge
            .apply_voxel_edits(&NativeVoxelEditTransaction {
                session,
                edits: floor.as_ptr(),
                edits_len: floor.len(),
                ..Default::default()
            })
            .unwrap();
        session
    }

    #[test]
    fn vertex_occlusion_strength_clamps_to_zero_to_one() {
        let mut bridge = RuntimeSpatialBridge::new();
        let session = dual_contoured_floor(&mut bridge);
        for (requested, applied) in [(1.5, 1.0), (-0.5, 0.0), (f32::NAN, 0.0), (0.25, 0.25)] {
            bridge
                .configure_voxel_vertex_occlusion(&NativeVoxelVertexOcclusionRequest {
                    session,
                    strength: requested,
                })
                .unwrap();
            assert_eq!(
                bridge
                    .session_mut(session)
                    .unwrap()
                    .scene
                    .mesh_options()
                    .vertex_occlusion,
                applied
            );
        }
    }

    /// A chunk's voxels as a product reads them to save them.
    struct SavedChunk {
        chunk: NativeVoxelChunkIdentity,
        samples: Vec<NativeVoxelDensitySample>,
        crossings: Vec<NativeVoxelBodyCrossing>,
    }

    fn saved_chunk(
        bridge: &mut RuntimeSpatialBridge,
        session: NativeSpatialSessionHandle,
        [x, y, z]: [i64; 3],
    ) -> SavedChunk {
        let chunk_box = NativeVoxelDensityReadRequest {
            session,
            min: native_address([x * 8, y * 8, z * 8]),
            size_x: 8,
            size_y: 8,
            size_z: 8,
        };
        let read = bridge.read_voxel_densities(chunk_box).unwrap();
        let samples = unsafe { std::slice::from_raw_parts(read.samples, read.samples_len) };
        let samples = samples.to_vec();
        let read = bridge.read_voxel_crossings(chunk_box).unwrap();
        let crossings = unsafe { std::slice::from_raw_parts(read.crossings, read.crossings_len) };
        SavedChunk {
            chunk: native_chunk([x, y, z]),
            samples,
            crossings: crossings.to_vec(),
        }
    }

    fn stream(
        bridge: &mut RuntimeSpatialBridge,
        session: NativeSpatialSessionHandle,
        kind: NativeVoxelResidencyOperationKind,
        saved: &SavedChunk,
        deferred: bool,
    ) -> Result<NativeVoxelResidencyReceipt, CsharpEngineServicesError> {
        let slots: Vec<_> = saved.samples.iter().map(|at| at.material_slot).collect();
        let densities: Vec<_> = saved.samples.iter().map(|at| at.density).collect();
        let operation = NativeVoxelResidencyOperation {
            kind,
            chunk: saved.chunk,
            material_count: slots.len() as u32,
            density_count: densities.len() as u32,
            crossing_count: saved.crossings.len() as u32,
            ..Default::default()
        };
        let receipt = bridge.apply_voxel_residency(&NativeVoxelResidencyTransaction {
            states: std::ptr::null(),
            states_len: 0,
            session,
            operations: &operation,
            operations_len: 1,
            material_slots: slots.as_ptr(),
            material_slots_len: slots.len(),
            densities: densities.as_ptr(),
            densities_len: densities.len(),
            deferred,
            crossings: saved.crossings.as_ptr(),
            crossings_len: saved.crossings.len(),
            cells: std::ptr::null(),
            cells_len: 0,
        });
        settle_built(bridge, session);
        receipt
    }

    #[test]
    fn chunks_in_arrays_of_their_own_are_what_they_are_in_the_transactions() {
        let slots: [Vec<u32>; 2] = [(0..8).collect(), vec![3; 8]];
        let states: [Vec<u32>; 2] = [vec![0; 8], (1..9).collect()];
        let densities: Vec<f32> = (0..8).map(|at| 0.5 - at as f32).collect();
        let admit = |x: i64, density_count| NativeVoxelResidencyOperation {
            chunk: native_chunk([x, 0, 0]),
            material_offset: x as u32 * 8,
            material_count: 8,
            density_count,
            ..Default::default()
        };
        let evict = NativeVoxelResidencyOperation {
            kind: NativeVoxelResidencyOperationKind::Evict,
            chunk: native_chunk([2, 0, 0]),
            ..Default::default()
        };
        let operations = [admit(0, 8), admit(1, 0), evict];
        let (all_slots, all_states) = (slots.concat(), states.concat());
        let together = NativeVoxelResidencyTransaction {
            states: all_states.as_ptr(),
            states_len: all_states.len(),
            session: NativeSpatialSessionHandle::default(),
            operations: operations.as_ptr(),
            operations_len: operations.len(),
            material_slots: all_slots.as_ptr(),
            material_slots_len: all_slots.len(),
            densities: densities.as_ptr(),
            densities_len: densities.len(),
            deferred: false,
            crossings: std::ptr::null(),
            crossings_len: 0,
            cells: std::ptr::null(),
            cells_len: 0,
        };
        let own = |slots: &[u32], states: &[u32], densities: &[f32]| NativeVoxelResidencyCells {
            material_slots: slots.as_ptr(),
            material_slots_len: slots.len(),
            states: states.as_ptr(),
            states_len: states.len(),
            densities: densities.as_ptr(),
            densities_len: densities.len(),
        };
        // The first chunk has no states, which are 0 then.
        let cells = [
            own(&slots[0], &[], &densities),
            own(&slots[1], &states[1], &[]),
            own(&[], &[], &[]),
        ];
        let apart = NativeVoxelResidencyTransaction {
            states_len: 0,
            material_slots_len: 0,
            densities_len: 0,
            cells: cells.as_ptr(),
            cells_len: cells.len(),
            ..together
        };
        let grid = (GridId::new(1), ChunkDims::new(2, 2, 2).unwrap());
        let read = |transaction| {
            let operations = translate_residency(transaction, grid).unwrap();
            let cells = operations.into_iter().map(|operation| match operation {
                VoxelChunkResidencyOperation::Put { chunk, cells } => (chunk, Some(cells)),
                other => (other.chunk(), None),
            });
            cells.collect::<Vec<_>>()
        };
        assert_eq!(read(&apart), read(&together));
        let one_short = NativeVoxelResidencyTransaction {
            cells_len: 2,
            ..apart
        };
        assert!(translate_residency(&one_short, grid).is_err());
    }

    /// The floor with a box cut into it over a seam of its chunks and a piece
    /// broken out beside it, saved chunk by chunk, streamed out and in again.
    #[test]
    fn a_cut_and_a_break_come_back_as_they_were_from_what_was_read() {
        let mut bridge = RuntimeSpatialBridge::new();
        let session = dual_contoured_floor(&mut bridge);
        let cut = VoxelDensityEdit::Brush {
            shape: VoxelDensityShape::Box {
                min: [5.3, 1.4, 5.6],
                max: [10.7, 9.0, 9.2],
            },
            operation: VoxelDensityOperation::Subtract,
            material_slot: 1,
        };
        bridge.apply_scene_surface(session, cut).unwrap();
        let scene = &bridge.session_mut(session).unwrap().scene;
        let piece: Vec<_> = scene
            .solid_voxels()
            .into_iter()
            .filter(|[x, y, z]| (11..14).contains(x) && *y > 0 && (6..10).contains(z))
            .collect();
        let broken = scene.detach_voxels(piece).unwrap().broken.unwrap();
        bridge.apply_scene_surface(session, broken).unwrap();

        let meshes = |bridge: &mut RuntimeSpatialBridge| -> Vec<engine_spatial::VoxelMeshChunk> {
            let scene = &bridge.session_mut(session).unwrap().scene;
            scene.mesh_chunks().cloned().collect()
        };
        let made = meshes(&mut bridge);
        let chunks = [[0, 0, 0], [1, 0, 0], [0, 0, 1], [1, 0, 1]];
        for deferred in [false, true] {
            let mut saved = chunks.map(|chunk| saved_chunk(&mut bridge, session, chunk));
            assert!(saved.iter().all(|chunk| !chunk.crossings.is_empty()));
            let mut all = |kind, saved: &[SavedChunk]| {
                for chunk in saved {
                    stream(&mut bridge, session, kind, chunk, deferred).unwrap();
                }
            };
            all(NativeVoxelResidencyOperationKind::Evict, &saved);
            all(NativeVoxelResidencyOperationKind::Admit, &saved);
            assert!(meshes(&mut bridge) == made, "deferred: {deferred}");
            // Without its crossings a chunk is another surface.
            let kept = std::mem::take(&mut saved[0].crossings);
            let replace = NativeVoxelResidencyOperationKind::Replace;
            stream(&mut bridge, session, replace, &saved[0], deferred).unwrap();
            assert!(meshes(&mut bridge) != made);
            saved[0].crossings = kept;
            stream(&mut bridge, session, replace, &saved[0], deferred).unwrap();
            assert!(meshes(&mut bridge) == made);
        }

        // A box across the seams reads the same crossings, counted from its
        // own first voxel.
        let read = bridge
            .read_voxel_crossings(NativeVoxelDensityReadRequest {
                session,
                min: native_address([4, -3, 5]),
                size_x: 9,
                size_y: 20,
                size_z: 6,
            })
            .unwrap();
        let read = unsafe { std::slice::from_raw_parts(read.crossings, read.crossings_len) };
        let scene = &bridge.session_mut(session).unwrap().scene;
        let mut within = 0;
        for (coordinate, chunk) in scene.voxel_world().resident_chunks() {
            let first = scene.voxel_world().grid().chunk_origin_voxel(coordinate);
            for (local, axis, crossing) in chunk.edge_crossings() {
                let at = [
                    first.x + i64::from(local.x) - 4,
                    first.y + i64::from(local.y) + 3,
                    first.z + i64::from(local.z) - 5,
                ];
                if !(0..3).all(|k| (0..[9, 20, 6][k]).contains(&at[k])) {
                    continue;
                }
                within += 1;
                assert!(read.iter().any(|read| {
                    [read.cell.x, read.cell.y, read.cell.z].map(i64::from) == at
                        && read.axis as usize == axis
                        && read.at == crossing.at
                        && [read.normal.x, read.normal.y, read.normal.z] == crossing.normal
                }));
            }
        }
        assert!(within > 0 && read.len() == within);

        // A crossing past the chunk is refused, and the scene stays.
        let mut wrong = saved_chunk(&mut bridge, session, [0, 0, 0]);
        wrong.crossings[0].cell.x = 8;
        let kind = NativeVoxelResidencyOperationKind::Replace;
        assert!(stream(&mut bridge, session, kind, &wrong, false).is_err());
        assert!(meshes(&mut bridge) == made);
    }

    /// A stamp of an implicit sphere carves what the sphere brush carves; a
    /// sphere scaled up by a transform (whose values are not distances)
    /// carves the same once its values are divided by its gradient; a stamp
    /// adds and paints as brushes do (#9505).
    #[test]
    fn an_implicit_stamp_carves_as_the_brush_of_its_shape() {
        let mut appearance = crate::appearance::RuntimeAppearanceBridge::over_content(
            render_projection::RuntimeAppearanceCatalog::default(),
            crate::StagedContent::default(),
        );
        let mut implicit = crate::implicit_surfaces::RuntimeImplicitBridge::new();
        let surfaces = crate::implicit_surfaces::api(&mut implicit, &mut appearance);
        let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        let mut field = NativeImplicitFieldHandle { value: 0 };
        assert_eq!(
            unsafe { (surfaces.create_field)(surfaces.context, &mut field, &mut error) },
            ABI_OK
        );
        let centre = NativeVec3 {
            x: 8.0,
            y: 4.0,
            z: 8.0,
        };
        let mut exact = NativeImplicitNode { value: 0 };
        assert_eq!(
            unsafe {
                (surfaces.add_sphere)(
                    surfaces.context,
                    NativeImplicitSphereRequest {
                        field,
                        center: centre,
                        radius: 3.0,
                    },
                    &mut exact,
                    &mut error,
                )
            },
            ABI_OK
        );
        let mut unit = NativeImplicitNode { value: 0 };
        assert_eq!(
            unsafe {
                (surfaces.add_sphere)(
                    surfaces.context,
                    NativeImplicitSphereRequest {
                        field,
                        center: NativeVec3::default(),
                        radius: 1.0,
                    },
                    &mut unit,
                    &mut error,
                )
            },
            ABI_OK
        );
        let mut scaled = NativeImplicitNode { value: 0 };
        assert_eq!(
            unsafe {
                (surfaces.transform)(
                    surfaces.context,
                    NativeImplicitTransformRequest {
                        field,
                        source: unit,
                        transform: NativeTransform {
                            translation: centre,
                            rotation: NativeQuat {
                                x: 0.0,
                                y: 0.0,
                                z: 0.0,
                                w: 1.0,
                            },
                            scale: NativeVec3 {
                                x: 3.0,
                                y: 3.0,
                                z: 3.0,
                            },
                        },
                    },
                    &mut scaled,
                    &mut error,
                )
            },
            ABI_OK
        );

        let mut brushed = RuntimeSpatialBridge::new();
        let session = dual_contoured_floor(&mut brushed);
        let brush = brushed
            .apply_density(
                session,
                &[VoxelDensityEdit::Brush {
                    shape: VoxelDensityShape::Sphere {
                        center: [8.0, 4.0, 8.0],
                        radius: 3.0,
                    },
                    operation: VoxelDensityOperation::Subtract,
                    material_slot: 1,
                }],
            )
            .unwrap();
        assert!(brush.solidity_changes > 0);
        for node in [exact, scaled] {
            let mut stamped = RuntimeSpatialBridge::new();
            stamped.bind_implicit(&mut implicit);
            let session = dual_contoured_floor(&mut stamped);
            let stamp = stamped
                .stamp_voxel_implicit(&NativeVoxelImplicitStampRequest {
                    session,
                    field,
                    node,
                    bounds_min: NativeVec3 {
                        x: 5.0,
                        y: 1.0,
                        z: 5.0,
                    },
                    bounds_max: NativeVec3 {
                        x: 11.0,
                        y: 7.0,
                        z: 11.0,
                    },
                    operation: NativeVoxelDensityOperation::Subtract,
                    strength: 0.0,
                    material_slot: 1,
                })
                .unwrap();
            assert_eq!(
                (stamp.solidity_changes, stamp.solid_voxel_count),
                (brush.solidity_changes, brush.solid_voxel_count),
                "node {}",
                node.value
            );
            // Adding the sphere back fills the hole (and the sphere's crown
            // above the floor, within the bounds and the brush margin).
            let filled = stamped
                .stamp_voxel_implicit(&NativeVoxelImplicitStampRequest {
                    session,
                    field,
                    node,
                    bounds_min: NativeVec3 {
                        x: 5.0,
                        y: 1.0,
                        z: 5.0,
                    },
                    bounds_max: NativeVec3 {
                        x: 11.0,
                        y: 4.0,
                        z: 11.0,
                    },
                    operation: NativeVoxelDensityOperation::Add,
                    strength: 0.0,
                    material_slot: 2,
                })
                .unwrap();
            assert!(filled.solid_voxel_count > 16 * 16 * 4);
            assert_eq!(
                filled.solidity_changes,
                stamp.solidity_changes + (filled.solid_voxel_count - 16 * 16 * 4) as u32
            );
        }

        // A stamp needs live field and node handles, and bounds covering a
        // voxel: bounds inverted past the brush margin cover none.
        let mut stamped = RuntimeSpatialBridge::new();
        stamped.bind_implicit(&mut implicit);
        let session = dual_contoured_floor(&mut stamped);
        let request = NativeVoxelImplicitStampRequest {
            session,
            field,
            node: exact,
            bounds_min: NativeVec3 {
                x: 11.0,
                y: 1.0,
                z: 5.0,
            },
            bounds_max: NativeVec3 {
                x: 5.0,
                y: 7.0,
                z: 11.0,
            },
            operation: NativeVoxelDensityOperation::Subtract,
            strength: 0.0,
            material_slot: 1,
        };
        assert!(stamped.stamp_voxel_implicit(&request).is_err());
        assert!(stamped
            .stamp_voxel_implicit(&NativeVoxelImplicitStampRequest {
                node: NativeImplicitNode { value: 999 },
                bounds_min: NativeVec3 {
                    x: 5.0,
                    y: 1.0,
                    z: 5.0
                },
                ..request
            })
            .is_err());
        assert!(stamped
            .stamp_voxel_implicit(&NativeVoxelImplicitStampRequest {
                bounds_min: NativeVec3 {
                    x: f32::NAN,
                    y: 1.0,
                    z: 5.0
                },
                ..request
            })
            .is_err());
        // A flat box stamps the voxels within the brush margin of it.
        let flat = stamped
            .stamp_voxel_implicit(&NativeVoxelImplicitStampRequest {
                bounds_min: NativeVec3 {
                    x: 8.0,
                    y: 1.0,
                    z: 5.0,
                },
                bounds_max: NativeVec3 {
                    x: 8.0,
                    y: 7.0,
                    z: 11.0,
                },
                ..request
            })
            .unwrap();
        assert!(flat.solidity_changes > 0);
    }

    fn set(address: NativeVoxelAddress, material_slot: u32) -> NativeVoxelEdit {
        NativeVoxelEdit {
            state: 0,
            kind: NativeVoxelEditKind::Set,
            address,
            material_slot,
        }
    }

    fn copied_utf8(value: NativeUtf8Slice) -> String {
        let bytes = unsafe { std::slice::from_raw_parts(value.bytes, value.len) };
        std::str::from_utf8(bytes).unwrap().to_owned()
    }

    #[test]
    fn direct_light_sample_uses_live_voxel_occlusion_and_reports_revision() {
        let mut bridge = RuntimeSpatialBridge::new();
        let session = create_session(&mut bridge);
        let api = api(&mut bridge);
        let edits = [set(NativeVoxelAddress { x: 0, y: 0, z: 0 }, 1)];
        bridge
            .apply_voxel_edits(&NativeVoxelEditTransaction {
                session,
                edits: edits.as_ptr(),
                edits_len: 1,
                ..Default::default()
            })
            .unwrap();
        let light = NativeLightDescriptor {
            kind: NativeLightKind::Point,
            color: NativeVec3 {
                x: 1.0,
                y: 1.0,
                z: 1.0,
            },
            intensity: 10.0,
            enabled: true,
            position: NativeVec3 {
                x: 2.5,
                y: 0.5,
                z: 0.5,
            },
            direction: NativeVec3 {
                x: 0.0,
                y: 1.0,
                z: 0.0,
            },
            has_range: true,
            range: 10.0,
            decay: 2.0,
            outer_angle_radians: 0.0,
            penumbra: 0.0,
            shadow_intent: NativeLightShadowIntent::Requested,
            shadow_resolution: 0,
            shadow_priority: 0,
            shadow_soft: false,
            ground_color: Default::default(),
        };
        let mut request = NativeVoxelLightSampleRequest {
            session,
            address: NativeVoxelAddress { x: -1, y: 0, z: 0 },
            offset: NativeVec3 {
                x: 0.5,
                y: 0.5,
                z: 0.5,
            },
            normal: NativeVec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            directional_distance: 20.0,
            lights: &light,
            lights_len: 1,
        };
        let mut result: NativeVoxelLightSample = unsafe { std::mem::zeroed() };
        let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe { (api.sample_direct_lighting)(api.context, &request, &mut result, &mut error) },
            ABI_OK
        );
        assert_eq!(result.luminance, 0.0);
        assert_eq!(result.occluded_lights, 1);
        assert!(result.source_revision > 0);
        request.address.x = 1;
        assert_eq!(
            unsafe { (api.sample_direct_lighting)(api.context, &request, &mut result, &mut error) },
            ABI_OK
        );
        assert!(result.luminance > 0.0);
        assert_eq!(result.occluded_lights, 0);
        request.directional_distance = f32::NAN;
        assert_eq!(
            unsafe { (api.sample_direct_lighting)(api.context, &request, &mut result, &mut error) },
            0
        );
        assert_ne!(error.diagnostics_len, 0);
    }

    #[test]
    fn what_a_cut_leaves_loose_comes_back_piece_by_piece() {
        let mut bridge = RuntimeSpatialBridge::new();
        let session = create_session(&mut bridge);
        let at = |x, y, z| NativeVoxelAddress { x, y, z };
        // A post with an arm each way, and a lamp on one of them.
        let post = (0..6).map(|y| at(0, y, 0));
        let arms = (-3..4).filter(|x| *x != 0).map(|x| at(x, 4, 0));
        let edits: Vec<_> = (post.chain(arms).map(|at| set(at, 1)))
            .chain([set(at(3, 3, 0), 2)])
            .collect();
        let api = api(&mut bridge);
        let mut edited = NativeVoxelEditReceipt::default();
        let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        let transaction = NativeVoxelEditTransaction {
            session,
            edits: edits.as_ptr(),
            edits_len: edits.len(),
            ..Default::default()
        };
        let status =
            unsafe { (api.apply_edits)(api.context, &transaction, &mut edited, &mut error) };
        assert_eq!(status, ABI_OK);

        let cut = [at(1, 4, 0), at(-1, 4, 0)];
        let ground = [NativeVoxelBodySceneRegion {
            min: at(-100, -100, -100),
            max: at(100, 1, 100),
        }];
        let lamp = [2];
        let mut search = |most_voxels, ground_slots: &[u32], ignored_slots: &[u32]| {
            let request = NativeVoxelLooseRequest {
                session,
                cut: cut.as_ptr(),
                cut_len: cut.len(),
                cut_regions: std::ptr::null(),
                cut_regions_len: 0,
                ground_regions: ground.as_ptr(),
                ground_regions_len: 1,
                ground_slots: ground_slots.as_ptr(),
                ground_slots_len: ground_slots.len(),
                ignored_regions: std::ptr::null(),
                ignored_regions_len: 0,
                ignored_slots: ignored_slots.as_ptr(),
                ignored_slots_len: ignored_slots.len(),
                most_voxels,
            };
            let mut found = std::mem::MaybeUninit::uninit();
            let status =
                unsafe { (api.find_loose)(api.context, &request, found.as_mut_ptr(), &mut error) };
            assert_eq!(status, ABI_OK);
            let found = unsafe { found.assume_init() };
            let voxels = unsafe { std::slice::from_raw_parts(found.voxels, found.voxels_len) };
            let pieces = unsafe { std::slice::from_raw_parts(found.pieces, found.pieces_len) };
            let pieces: Vec<Vec<_>> = (pieces.iter())
                .map(|piece| {
                    let first = piece.first as usize;
                    let of = &voxels[first..first + piece.count as usize];
                    let mut of: Vec<_> = of.iter().map(|at| [at.x, at.y, at.z]).collect();
                    of.sort_unstable();
                    of
                })
                .collect();
            (pieces, found.too_large_count)
        };
        let west = vec![[-3, 4, 0], [-2, 4, 0]];
        let lit = vec![[2, 4, 0], [3, 3, 0], [3, 4, 0]];
        assert_eq!(search(0, &[], &[]), (vec![lit, west.clone()], 0));
        // The post is as much too large as the lit arm.
        assert_eq!(search(2, &[], &[]), (vec![west.clone()], 2));
        assert_eq!(search(0, &lamp, &[]), (vec![west.clone()], 0));
        let dark = vec![[2, 4, 0], [3, 4, 0]];
        assert_eq!(search(0, &[], &lamp), (vec![dark, west], 0));
    }

    #[test]
    fn mutation_callbacks_return_typed_no_change_outcomes() {
        let mut bridge = RuntimeSpatialBridge::new();
        let session = create_session(&mut bridge);
        let api = api(&mut bridge);
        let edit = [set(NativeVoxelAddress { x: 1, y: 0, z: 0 }, 2)];
        let mut accepted = NativeVoxelEditReceipt::default();
        let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        assert_eq!(
            unsafe {
                (api.apply_edits)(
                    api.context,
                    &NativeVoxelEditTransaction {
                        session,
                        edits: edit.as_ptr(),
                        edits_len: edit.len(),
                        ..Default::default()
                    },
                    &mut accepted,
                    &mut error,
                )
            },
            ABI_OK
        );
        assert_eq!(error.diagnostics_len, 0);

        let mut no_change = NativeVoxelEditReceipt::default();
        let mut no_change_error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        assert_eq!(
            unsafe {
                (api.apply_edits)(
                    api.context,
                    &NativeVoxelEditTransaction {
                        session,
                        edits: edit.as_ptr(),
                        edits_len: edit.len(),
                        ..Default::default()
                    },
                    &mut no_change,
                    &mut no_change_error,
                )
            },
            ABI_OK
        );
        assert_eq!(no_change_error.diagnostics_len, 0);
        assert_eq!(no_change.accepted_revision, accepted.accepted_revision);

        let invalid = [NativeVoxelEdit {
            state: 0,
            kind: NativeVoxelEditKind::Set,
            address: NativeVoxelAddress { x: 2, y: 0, z: 0 },
            material_slot: u32::from(u16::MAX) + 1,
        }];
        let mut invalid_receipt = NativeVoxelEditReceipt::default();
        let mut invalid_error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        assert_eq!(
            unsafe {
                (api.apply_edits)(
                    api.context,
                    &NativeVoxelEditTransaction {
                        session,
                        edits: invalid.as_ptr(),
                        edits_len: invalid.len(),
                        ..Default::default()
                    },
                    &mut invalid_receipt,
                    &mut invalid_error,
                )
            },
            0
        );
        assert_eq!(invalid_error.diagnostics_len, 1);
        let diagnostic = unsafe { *invalid_error.diagnostics };
        assert_eq!(copied_utf8(diagnostic.code), "CSHARP_VOXEL_EDIT");
    }

    /// A residency transaction over 8-voxel chunks: one dense rock chunk per
    /// admitted coordinate (`seed` choosing its hollows) and the evictions.
    fn residency(
        bridge: &mut RuntimeSpatialBridge,
        session: NativeSpatialSessionHandle,
        admitted: &[([i64; 3], u32)],
        evicted: &[[i64; 3]],
        deferred: bool,
    ) -> NativeVoxelResidencyReceipt {
        let volume = 8 * 8 * 8;
        let mut slots = Vec::new();
        let mut operations = Vec::new();
        for (chunk, seed) in admitted {
            let offset = slots.len() as u32;
            slots.extend(
                (0..volume).map(|cell: u32| u32::from(!(cell * 7 + seed * 13).is_multiple_of(5))),
            );
            operations.push(NativeVoxelResidencyOperation {
                kind: NativeVoxelResidencyOperationKind::Admit,
                chunk: NativeVoxelChunkIdentity {
                    x: chunk[0],
                    y: chunk[1],
                    z: chunk[2],
                },
                material_offset: offset,
                material_count: volume,
                ..Default::default()
            });
        }
        for chunk in evicted {
            operations.push(NativeVoxelResidencyOperation {
                kind: NativeVoxelResidencyOperationKind::Evict,
                chunk: NativeVoxelChunkIdentity {
                    x: chunk[0],
                    y: chunk[1],
                    z: chunk[2],
                },
                ..Default::default()
            });
        }
        bridge
            .apply_voxel_residency(&NativeVoxelResidencyTransaction {
                states: std::ptr::null(),
                states_len: 0,
                session,
                operations: operations.as_ptr(),
                operations_len: operations.len(),
                material_slots: slots.as_ptr(),
                material_slots_len: slots.len(),
                densities: std::ptr::null(),
                densities_len: 0,
                deferred,
                crossings: std::ptr::null(),
                crossings_len: 0,
                cells: std::ptr::null(),
                cells_len: 0,
            })
            .unwrap()
    }

    /// What the published scene shows: its voxels, its meshes, and where a
    /// grid of rays meets its colliders.
    fn shown(bridge: &RuntimeSpatialBridge, session: NativeSpatialSessionHandle) -> Shown {
        let scene = bridge.collision_source().scene(session).unwrap();
        let meshes = scene
            .mesh_chunks()
            .map(|chunk| (chunk.chunk, chunk.content_hash))
            .collect();
        let rays = (0..32)
            .flat_map(|x| (0..24).map(move |z| [x as f64 + 0.5, 20.0, z as f64 + 0.5]))
            .map(|origin| {
                scene
                    .raycast(origin, [0.0, -1.0, 0.0], 30.0)
                    .map(|hit| hit.voxel)
            })
            .collect();
        (scene.material_voxels(), meshes, rays)
    }

    /// A scene's voxels, its chunks' mesh hashes, and the voxels rays meet.
    type Shown = (
        Vec<engine_spatial::MaterialVoxel>,
        Vec<([i64; 3], u64)>,
        Vec<Option<[i64; 3]>>,
    );

    /// One update of a stream: the chunks it admits, with their rock, and
    /// those it evicts.
    type StreamUpdate = (Vec<([i64; 3], u32)>, Vec<[i64; 3]>);

    /// Begin calls until every deferred rebuild of `session` has installed.
    fn settle_built(bridge: &mut RuntimeSpatialBridge, session: NativeSpatialSessionHandle) {
        while !bridge.session_mut(session).unwrap().deferred.is_empty() {
            bridge.settle_deferred_residency();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn deferred_residency_installs_once_built_as_a_synchronous_change_builds() {
        let (mut sync, mut deferred) = (RuntimeSpatialBridge::new(), RuntimeSpatialBridge::new());
        let (sync_session, session) = (create_session(&mut sync), create_session(&mut deferred));
        let block: Vec<_> = (0..2)
            .flat_map(|x| (0..2).map(move |z| ([x, 0, z], (x * 2 + z) as u32)))
            .collect();
        // Updates of a stream: what each admits and evicts.
        let updates: Vec<StreamUpdate> = vec![
            (block, vec![]),
            (vec![([2, 0, 0], 10)], vec![]),
            (vec![([2, 0, 1], 11)], vec![[0, 0, 0]]),
        ];
        for (admitted, evicted) in &updates {
            let sync_receipt = residency(&mut sync, sync_session, admitted, evicted, false);
            // A synchronous change meshes in the call.
            assert!(sync_receipt.rebuild_microseconds > 0);
            let before = shown(&deferred, session);
            let receipt = residency(&mut deferred, session, admitted, evicted, true);
            // Collision and meshes stay as they were within the call; the
            // receipt says which revision they show.
            assert_eq!(receipt.collision_revision, receipt.revision_before);
            assert_eq!(receipt.mesh_revision, receipt.revision_before);
            let during = shown(&deferred, session);
            assert_eq!((&during.1, &during.2), (&before.1, &before.2));
            settle_built(&mut deferred, session);
            assert_eq!(shown(&deferred, session), shown(&sync, sync_session));
        }

        // Updates whose rebuilds queue behind one another, none waited for:
        // they install in order as they are built.
        for (admitted, evicted) in [
            (vec![([3, 0, 0], 30), ([3, 0, 1], 31)], vec![]),
            (vec![([0, 0, 0], 32)], vec![[2, 0, 0]]),
            (vec![([2, 0, 0], 33)], vec![[3, 0, 1]]),
        ] {
            residency(&mut sync, sync_session, &admitted, &evicted, false);
            residency(&mut deferred, session, &admitted, &evicted, true);
            deferred.settle_deferred_residency();
        }
        settle_built(&mut deferred, session);
        assert_eq!(shown(&deferred, session), shown(&sync, sync_session));

        // Within one update: a chunk admitted, evicted and admitted again with
        // other rock while its rebuild is in flight, then edited.
        for (admitted, evicted) in [
            (vec![([1, 0, 2], 20)], vec![]),
            (vec![], vec![[1, 0, 2]]),
            (vec![([1, 0, 2], 21)], vec![]),
        ] {
            residency(&mut sync, sync_session, &admitted, &evicted, false);
            residency(&mut deferred, session, &admitted, &evicted, true);
        }
        let edits = [NativeVoxelEdit {
            kind: NativeVoxelEditKind::Clear,
            address: NativeVoxelAddress { x: 9, y: 7, z: 17 },
            material_slot: 0,
            state: 0,
        }];
        for (bridge, session) in [(&mut sync, sync_session), (&mut deferred, session)] {
            let _ = bridge.apply_voxel_edits(&NativeVoxelEditTransaction {
                session,
                edits: edits.as_ptr(),
                edits_len: edits.len(),
                ..Default::default()
            });
        }
        // The edit installed what was building first, waiting for it.
        assert!(deferred.session_mut(session).unwrap().deferred.is_empty());
        assert_eq!(shown(&deferred, session), shown(&sync, sync_session));
        let scene = deferred.collision_source().scene(session).unwrap();
        assert_eq!(
            scene.projection_revisions().collision(),
            scene.source_revision()
        );
    }
}
