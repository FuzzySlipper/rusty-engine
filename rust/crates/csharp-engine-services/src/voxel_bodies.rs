//! Voxel bodies: destructible objects made of cells, which a product creates
//! and lands batches of hits on. `svc_volume::VoxelBodies` holds the cells and
//! commits the edits; this bridge gives the bodies their C# handles and turns
//! each edit's record into the product's receipt.
//!
//! A body's handle is its `VoxelBodyId`, which is never used again. So a
//! reference to a body that is gone is still understood: reading it says that
//! it is not present, and a hit that arrives after the shot that finished it
//! changes nothing.
//!
//! A body the product bound to a Dynamics world has its place from the solver.
//! It is read here when something asks for it, and an edit starts from it.

mod blows;
mod model;
mod presentation;
mod scene;

pub(crate) use presentation::Surroundings;

use std::{
    collections::BTreeMap,
    ffi::c_void,
    sync::Arc,
    time::{Duration, Instant},
};

use core_space::{ChunkDims, LocalVoxelCoord, LocalVoxelRegion, VoxelCoord, WorldPos};
use core_voxel::{VoxelMaterialId, VoxelState, VoxelValue};
use csharp_engine_abi::*;
use engine_spatial::{
    DynamicsVoxelWeight, EdgeCrossing, SurfaceMeshOptions, VacatedTo, VoxelBodies, VoxelBody,
    VoxelBodyBatch, VoxelBodyEdit, VoxelBodyId, VoxelBodyMotion, VoxelBodyPose, VoxelBodyState,
    VoxelBrush, VoxelBrushShape, VoxelJolt, VoxelPieces, VoxelScorch, VoxelShatter,
    DEFAULT_DENSITY_MAGNITUDE,
};

use crate::{
    composition::borrowed_slice,
    debris::{self, Drawn, Flight, Gone, Grid, Thrown, CRUMBLES, HIT},
    dynamics::RuntimeDynamicsBridge,
    operation_diagnostics::{serve, BorrowedResult},
    spatial::RuntimeSpatialBridge,
    CsharpEngineServicesError,
};

/// The block of cells a receipt reports changed bounds in.
const REGION_CELLS: u32 = 16;

/// Another bridge of the same EngineServiceSet, for the length of one call.
pub(crate) fn sibling<'a, T>(bridge: Option<*mut T>) -> Option<&'a mut T> {
    // SAFETY: each `bind_` method points at a sibling owner retained by
    // EngineServiceSet, whose bridges are called one at a time and never call
    // back into this one.
    bridge.map(|bridge| unsafe { &mut *bridge })
}

fn refused(message: impl Into<String>) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new("CSHARP_VOXEL_BODY", message)
}

#[derive(Default)]
pub(crate) struct RuntimeVoxelBodiesBridge {
    bodies: VoxelBodies,
    /// How the scene a body came from draws its surface, for each that has one.
    surfaces: BTreeMap<VoxelBodyId, Arc<SurfaceMeshOptions>>,
    /// The Dynamics body of each that has one, as last heard: the product may
    /// have disposed it since ([`Self::follow`]).
    bound: BTreeMap<VoxelBodyId, u64>,
    /// Bodies currently awake in Dynamics, tracked incrementally for
    /// [`Self::sync_place_bodies`] without querying sleeping bodies.
    place_awake: std::collections::BTreeSet<VoxelBodyId>,
    /// Monotonic revision and change log of bodies created, edited, moved,
    /// destroyed, or transitioned between awake and resting in Dynamics.
    place_seq: u64,
    place_events: Vec<(u64, VoxelBodyId)>,
    #[cfg(test)]
    place_sync_visits: usize,
    /// The sibling Dynamics bridge (`bind_dynamics`).
    dynamics: Option<*mut RuntimeDynamicsBridge>,
    /// The sibling Spatial bridge (`bind_spatial`).
    spatial: Option<*mut RuntimeSpatialBridge>,
    presentations: presentation::Presentations,
    /// The files that bodies are placed from.
    models: model::Models,
    /// The bodies that came of others or of a session in this call.
    parted: Vec<(VoxelBodyId, Parent)>,
    /// What the call's edits threw.
    thrown: Vec<Thrown>,
    result: BorrowedResult,
}

/// How the debris of an edit's cuts flies: of its cells, and then of its
/// brushes, as [`svc_volume::VacatedCell::cut`] counts them.
struct Hits<'a> {
    hits: &'a [NativeVoxelDebrisHit],
    /// Where each is, in cells.
    places: Vec<[f64; 3]>,
}

impl<'a> Hits<'a> {
    fn of(
        cells: &[(LocalVoxelCoord, VoxelValue)],
        brushes: &[VoxelBrush],
        hits: &'a [NativeVoxelDebrisHit],
        cell_size: f64,
    ) -> Self {
        let cells = (cells.iter()).map(|(cell, _)| cell.to_array().map(|at| f64::from(at) + 0.5));
        let brushes = (brushes.iter()).map(|brush| brush.center.map(|along| along / cell_size));
        let places = cells.chain(brushes).take(hits.len()).collect();
        Self { hits, places }
    }

    /// That of what a cut took.
    fn of_cut(&self, cut: Option<u32>) -> NativeVoxelDebrisHit {
        let hit = cut.and_then(|cut| self.hits.get(cut as usize));
        hit.copied().unwrap_or(HIT)
    }

    /// That of the cut nearest the middle of `region`.
    fn beside(&self, region: LocalVoxelRegion) -> NativeVoxelDebrisHit {
        let (low, high) = (region.min.to_array(), region.max.to_array());
        let middle = [0, 1, 2].map(|axis| f64::from(low[axis] + high[axis]) * 0.5);
        let apart = |at: &[f64; 3]| -> f64 {
            let off = [0, 1, 2].map(|axis| at[axis] - middle[axis]);
            off.iter().map(|off| off * off).sum()
        };
        (self.places.iter().zip(self.hits))
            .min_by(|(a, _), (b, _)| apart(a).total_cmp(&apart(b)))
            .map_or(HIT, |(_, hit)| *hit)
    }
}

/// What a body was a part of before it was one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Parent {
    /// A session's voxels; its first cell was this one.
    Session(NativeSpatialSessionHandle, [i64; 3]),
    /// A body, of which its first cell was this one.
    Body(VoxelBodyId, [u32; 3]),
}

impl RuntimeVoxelBodiesBridge {
    pub(crate) fn bind_dynamics(&mut self, dynamics: &mut RuntimeDynamicsBridge) {
        // The sibling bridge is retained by EngineServiceSet; the pointer is
        // refreshed while assembling the call table and used only during a
        // synchronous callback.
        self.dynamics = Some(dynamics as *mut RuntimeDynamicsBridge);
    }

    /// Record that `id` may have changed its presence, cells, pose, support,
    /// or resting state for [`crate::voxel_place`] reconciliation.
    pub(crate) fn note_place_body(&mut self, id: VoxelBodyId) {
        self.place_seq += 1;
        self.place_events.push((self.place_seq, id));
    }

    /// Bring a body to where the solver has it now. Returns its Dynamics body,
    /// if it still has one.
    fn follow(&mut self, id: VoxelBodyId) -> Option<u64> {
        let handle = *self.bound.get(&id)?;
        let dynamics = sibling(self.dynamics)?;
        let live = dynamics.voxel_body_pose(handle);
        let pose = live.or_else(|| dynamics.take_parted_voxel_body(id));
        let mut changed = false;
        if let (Some(pose), Some(body)) = (pose, self.bodies.get_mut(id)) {
            if body.pose() != pose {
                body.set_pose(pose);
                changed = true;
            }
        }
        if live.is_none() {
            self.bound.remove(&id);
            self.place_awake.remove(&id);
            changed = true;
        }
        if changed {
            self.note_place_body(id);
        }
        live.map(|_| handle)
    }

    /// The bodies that came of others or of a session since this was last
    /// asked, in order.
    pub(crate) fn take_parted(&mut self) -> Vec<(VoxelBodyId, Parent)> {
        std::mem::take(&mut self.parted)
    }

    /// What the edits since this was last asked had fly off.
    pub(crate) fn take_thrown(&mut self) -> Vec<Thrown> {
        std::mem::take(&mut self.thrown)
    }

    /// Every body the product has, where the solver has it now.
    pub(crate) fn where_they_are(&mut self) -> impl Iterator<Item = (VoxelBodyId, &VoxelBody)> {
        let bound: Vec<_> = self.bound.keys().copied().collect();
        for id in bound {
            self.follow(id);
        }
        let presentations = &self.presentations;
        (self.bodies.iter()).filter(|(id, _)| !presentations.is_swatch(*id))
    }

    /// A body where the solver has it now.
    pub(crate) fn body_now(&mut self, id: VoxelBodyId) -> Option<&VoxelBody> {
        self.follow(id);
        self.bodies.get(id)
    }

    pub(crate) fn body(&self, id: VoxelBodyId) -> Option<&VoxelBody> {
        self.bodies.get(id)
    }

    /// Update only awake or newly transitioned bodies from Dynamics
    /// (`O(awake + transitions)`), recording changes in `place_events` without
    /// walking or allocating over sleeping bodies.
    pub(crate) fn sync_place_bodies(&mut self) -> u64 {
        let delta = sibling(self.dynamics)
            .map(RuntimeDynamicsBridge::voxel_bodies_place_delta)
            .unwrap_or_default();
        if self.place_awake.is_empty() && delta.is_empty() {
            return self.place_seq;
        }
        let mut to_follow: Vec<VoxelBodyId> = self.place_awake.iter().copied().collect();
        let mut transitioned = Vec::new();
        for (id, rests) in delta {
            let changed = if rests {
                self.place_awake.remove(&id)
            } else {
                self.place_awake.insert(id)
            };
            if changed {
                transitioned.push(id);
            }
            to_follow.push(id);
        }
        to_follow.sort_unstable();
        to_follow.dedup();
        for id in to_follow {
            #[cfg(test)]
            {
                self.place_sync_visits += 1;
            }
            self.follow(id);
        }
        for id in transitioned {
            self.note_place_body(id);
        }
        self.place_seq
    }

    pub(crate) fn place_seq(&self) -> u64 {
        self.place_seq
    }

    pub(crate) fn place_events_since(&self, since: u64) -> &[(u64, VoxelBodyId)] {
        let start = self.place_events.partition_point(|(seq, _)| *seq <= since);
        &self.place_events[start..]
    }

    pub(crate) fn prune_place_events(&mut self, min_seen_seq: u64) {
        if self
            .place_events
            .last()
            .is_none_or(|(seq, _)| *seq <= min_seen_seq)
        {
            self.place_events.clear();
            return;
        }
        let keep = self
            .place_events
            .partition_point(|(seq, _)| *seq <= min_seen_seq);
        if keep > 0 {
            self.place_events.drain(..keep);
        }
    }

    /// Whether `id` currently stands still (either held by support or not
    /// awake in Dynamics), returning `(held, body)`.
    pub(crate) fn still_body(&self, id: VoxelBodyId) -> Option<(bool, &VoxelBody)> {
        if self.presentations.is_swatch(id) {
            return None;
        }
        let body = self.bodies.get(id)?;
        let held = body.support().count() > 0;
        (held || !self.place_awake.contains(&id)).then_some((held, body))
    }

    /// All currently still bodies, used once when initializing a new place.
    pub(crate) fn all_still(&self) -> impl Iterator<Item = (VoxelBodyId, bool, &VoxelBody)> + '_ {
        let place_awake = &self.place_awake;
        let presentations = &self.presentations;
        self.bodies.iter().filter_map(move |(id, body)| {
            if presentations.is_swatch(id) {
                return None;
            }
            let held = body.support().count() > 0;
            (held || !place_awake.contains(&id)).then_some((id, held, body))
        })
    }

    #[cfg(test)]
    pub(crate) fn place_sync_visits(&self) -> usize {
        self.place_sync_visits
    }

    /// The body a handle or reference names, unless it is gone. Refuses one
    /// that never named any.
    fn named(&self, value: u64) -> Result<Option<VoxelBodyId>, CsharpEngineServicesError> {
        let id = VoxelBodyId(value);
        if !self.bodies.issued(id) {
            return Err(refused(format!("no voxel body was ever named {value}")));
        }
        Ok(self.bodies.get(id).map(|_| id))
    }

    fn create(
        &mut self,
        request: &NativeVoxelBodyCreateRequest,
    ) -> Result<NativeVoxelBodyHandle, CsharpEngineServicesError> {
        // SAFETY: the generated caller keeps the request's arrays for the call.
        let (slots, states, support, protected, densities, crossings) = unsafe {
            (
                borrowed_slice(
                    request.material_slots,
                    request.material_slots_len,
                    "voxel body material slots",
                )?,
                borrowed_slice(request.states, request.states_len, "voxel body states")?,
                borrowed_slice(
                    request.support_cells,
                    request.support_cells_len,
                    "voxel body support",
                )?,
                borrowed_slice(
                    request.protected_cells,
                    request.protected_cells_len,
                    "voxel body protected cells",
                )?,
                borrowed_slice(
                    request.densities,
                    request.densities_len,
                    "voxel body densities",
                )?,
                borrowed_slice(
                    request.crossings,
                    request.crossings_len,
                    "voxel body crossings",
                )?,
            )
        };
        let NativeVoxelBodyCell { x, y, z } = request.size;
        let dims = ChunkDims::new(x, y, z)
            .filter(|dims| dims.volume() == slots.len() as u64)
            .filter(|_| states.is_empty() || states.len() == slots.len())
            .ok_or_else(|| {
                refused(format!(
                    "a body of {x} by {y} by {z} cells takes a material slot, and a state or none, for each; {} and {} were given",
                    slots.len(),
                    states.len()
                ))
            })?;
        if !(request.cell_size.is_finite() && request.cell_size > 0.0) {
            return Err(refused(format!(
                "a voxel body's cells are {} metres wide",
                request.cell_size
            )));
        }
        let values = slots
            .iter()
            .enumerate()
            .map(|(index, &slot)| value(slot, states.get(index).copied().unwrap_or(0)))
            .collect::<Result<Vec<_>, _>>()?;
        let origin = request.texture_origin;
        let mut body = VoxelBody::new(dims, request.cell_size, &values)
            .map_err(|error| refused(error.to_string()))?
            .with_support(within(support, dims))
            .with_protected(within(protected, dims))
            .with_pose(pose(request.transform)?)
            .with_texture_origin(VoxelCoord::new(origin.x, origin.y, origin.z));
        let Some(occupied) = body.occupied() else {
            return Err(refused("a voxel body has at least one solid cell"));
        };
        let session = request.surface_session.session;
        let mut surface = None;
        if session != NativeSpatialSessionHandle::default() {
            let scene = &self.spatial()?.session_mut(session)?.scene;
            let mut slots = body.palette().values().iter();
            let smooth = slots.any(|value| {
                let slot = value.material();
                slot.is_some_and(|slot| !scene.draws_cubes(slot.raw()))
            });
            surface = smooth.then(|| Arc::new(scene.mesh_options().clone()));
        } else if !(densities.is_empty() && crossings.is_empty()) {
            return Err(refused(
                "a body with densities takes the session whose surface it is to have",
            ));
        }
        if surface.is_some() {
            let (min, max) = (occupied.min.to_array(), occupied.max.to_array());
            let size = dims.to_array();
            // A break and a mesh read the cell past every solid one.
            if (0..3).any(|axis| min[axis] == 0 || max[axis] == size[axis]) {
                return Err(refused(
                    "a body with a surface has an empty cell on every side of its grid",
                ));
            }
            let on_the_faces;
            let densities = match densities {
                [] => {
                    on_the_faces = vec![DEFAULT_DENSITY_MAGNITUDE; slots.len()];
                    &on_the_faces
                }
                given => given,
            };
            let crossings = crossings.iter().map(|crossing| {
                let NativeVec3 { x, y, z } = crossing.normal;
                let normal = [x, y, z];
                let at = crossing.at;
                let known = EdgeCrossing { at, normal };
                (cell(crossing.cell), crossing.axis as usize, known)
            });
            body = body
                .with_surface(densities, crossings)
                .map_err(|error| refused(error.to_string()))?;
        }
        let id = self.bodies.insert(body);
        self.surfaces.extend(surface.map(|surface| (id, surface)));
        self.note_place_body(id);
        Ok(NativeVoxelBodyHandle { value: id.0 })
    }

    fn take(
        &mut self,
        body: NativeVoxelBodyReference,
    ) -> Result<NativeVoxelBodyHandle, CsharpEngineServicesError> {
        self.named(body.value)?;
        Ok(NativeVoxelBodyHandle { value: body.value })
    }

    fn destroy(&mut self, body: NativeVoxelBodyHandle) -> Result<(), CsharpEngineServicesError> {
        if let Some(id) = self.named(body.value)? {
            self.bodies.remove(id);
            self.place_awake.remove(&id);
            self.surfaces.remove(&id);
            self.note_place_body(id);
            if let (Some(handle), Some(dynamics)) = (self.bound.remove(&id), sibling(self.dynamics))
            {
                dynamics.release_voxel_body(handle, id)?;
            }
        }
        Ok(())
    }

    fn bind(
        &mut self,
        request: &NativeVoxelBodyBindRequest,
        weights: &[NativeVoxelBodyWeight],
    ) -> Result<NativeDynamicsBodyHandle, CsharpEngineServicesError> {
        let id = self.living(request.body)?;
        if self.follow(id).is_some() {
            return Err(refused(
                "the body is already in a Dynamics world; dispose its DynamicsBody to take it out",
            ));
        }
        let (Some(body), Some(dynamics)) = (self.bodies.get(id), sibling(self.dynamics)) else {
            return Err(refused("the host has no Dynamics"));
        };
        let surface = self.surfaces.get(&id);
        let weights = (weights.iter())
            .map(|row| {
                Ok(DynamicsVoxelWeight {
                    material: VoxelMaterialId::new(slot(row.material_slot)?),
                    density: f64::from(row.density),
                })
            })
            .collect::<Result<Vec<_>, CsharpEngineServicesError>>()?;
        let handle = dynamics.bind_voxel_body(
            request.world.value,
            id,
            body,
            surface,
            &request.properties,
            &weights,
        )?;
        self.bound.insert(id, handle);
        self.note_place_body(id);
        Ok(NativeDynamicsBodyHandle { value: handle })
    }

    fn take_dynamics_body(
        &mut self,
        body: NativeVoxelBodyReference,
    ) -> Result<NativeDynamicsBodyHandle, CsharpEngineServicesError> {
        self.living(body)
            .and_then(|id| self.in_a_world(id))
            .map(|value| NativeDynamicsBodyHandle { value })
    }

    fn set_properties(
        &mut self,
        request: &NativeVoxelBodyPropertiesRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let id = self.living(request.body)?;
        let handle = self.in_a_world(id)?;
        sibling(self.dynamics).map_or(Ok(()), |dynamics| {
            dynamics.set_voxel_body_properties(handle, &request.properties)
        })
    }

    /// The body a reference names, which has to be there still.
    fn living(
        &self,
        body: NativeVoxelBodyReference,
    ) -> Result<VoxelBodyId, CsharpEngineServicesError> {
        self.named(body.value)?
            .ok_or_else(|| refused(format!("voxel body {} is gone", body.value)))
    }

    fn in_a_world(&mut self, id: VoxelBodyId) -> Result<u64, CsharpEngineServicesError> {
        self.follow(id).ok_or_else(|| {
            refused(format!(
                "voxel body {} is in no Dynamics world; bind it first",
                id.0
            ))
        })
    }

    fn set_pose(
        &mut self,
        request: NativeVoxelBodyPoseRequest,
    ) -> Result<NativeVoxelBodyReadout, CsharpEngineServicesError> {
        let pose = pose(request.transform)?;
        if let Some(id) = self.named(request.body.value)? {
            match (self.follow(id), sibling(self.dynamics)) {
                (Some(handle), Some(dynamics)) => dynamics.move_voxel_body(handle, pose)?,
                _ => self
                    .bodies
                    .get_mut(id)
                    .into_iter()
                    .for_each(|body| body.set_pose(pose)),
            }
            self.note_place_body(id);
        }
        self.read(request.body)
    }

    fn read(
        &mut self,
        body: NativeVoxelBodyReference,
    ) -> Result<NativeVoxelBodyReadout, CsharpEngineServicesError> {
        let Some(id) = self.named(body.value)? else {
            return Ok(NativeVoxelBodyReadout::default());
        };
        let dynamics_body = NativeDynamicsBodyReference {
            value: self.follow(id).unwrap_or(0),
        };
        let Some(body) = self.bodies.get(id) else {
            return Ok(NativeVoxelBodyReadout::default());
        };
        let origin = body.texture_origin();
        Ok(NativeVoxelBodyReadout {
            state: native_state(body.state()),
            size: native_size(body.dims()),
            cell_size: body.cell_size(),
            transform: native_pose(body.pose()),
            texture_origin: NativeVoxelAddress {
                x: origin.x,
                y: origin.y,
                z: origin.z,
            },
            dynamics_body,
        })
    }

    fn read_cell(
        &mut self,
        request: NativeVoxelBodyCellReadRequest,
    ) -> Result<NativeVoxelBodyCellValue, CsharpEngineServicesError> {
        let Some(body) = self
            .named(request.body.value)?
            .and_then(|id| self.bodies.get(id))
        else {
            return Ok(NativeVoxelBodyCellValue::default());
        };
        let dims = body.dims();
        let cell = LocalVoxelCoord::new(request.cell.x, request.cell.y, request.cell.z);
        if cell.x >= dims.x() || cell.y >= dims.y() || cell.z >= dims.z() {
            return Ok(NativeVoxelBodyCellValue::default());
        }
        Ok(native_value(body.value(cell)))
    }

    fn read_cells(
        &mut self,
        body: NativeVoxelBodyReference,
    ) -> Result<NativeVoxelBodyCellsResult, CsharpEngineServicesError> {
        let body = self.named(body.value)?.and_then(|id| self.bodies.get(id));
        let cells: Vec<_> = body
            .into_iter()
            .flat_map(|body| body.cells().iter())
            .map(|(_, value)| native_value(value))
            .collect();
        let result = NativeVoxelBodyCellsResult {
            cells: cells.as_ptr(),
            cells_len: cells.len(),
        };
        self.result.hold(cells);
        Ok(result)
    }

    fn read_support(
        &mut self,
        body: NativeVoxelBodyReference,
    ) -> Result<NativeVoxelBodySupportResult, CsharpEngineServicesError> {
        let body = self.named(body.value)?.and_then(|id| self.bodies.get(id));
        let cells = body.into_iter().flat_map(|body| body.support().iter());
        let cells = cells.map(|cell| {
            let [x, y, z] = cell.to_array().map(|at| at + 1);
            LocalVoxelRegion::new(cell, LocalVoxelCoord::new(x, y, z))
        });
        let boxes = (0..3).fold(cells.collect(), joined);
        let regions: Vec<_> = boxes.into_iter().map(native_region).collect();
        let result = NativeVoxelBodySupportResult {
            regions: regions.as_ptr(),
            regions_len: regions.len(),
        };
        self.result.hold(regions);
        Ok(result)
    }

    fn read_surface(
        &mut self,
        body: NativeVoxelBodyReference,
    ) -> Result<NativeVoxelBodySurfaceResult, CsharpEngineServicesError> {
        let body = self.named(body.value)?.and_then(|id| self.bodies.get(id));
        let cells = body.map(|body| body.cells());
        let densities = cells
            .and_then(|cells| cells.densities())
            .unwrap_or_default();
        let crossings = cells.into_iter().flat_map(|cells| cells.edge_crossings());
        let crossings: Vec<_> = crossings
            .map(|(cell, axis, EdgeCrossing { at, normal })| {
                let [x, y, z] = normal;
                NativeVoxelBodyCrossing {
                    cell: native_cell(cell),
                    axis: axis as u32,
                    at,
                    normal: NativeVec3 { x, y, z },
                }
            })
            .collect();
        let result = NativeVoxelBodySurfaceResult {
            densities: densities.as_ptr(),
            densities_len: densities.len(),
            crossings: crossings.as_ptr(),
            crossings_len: crossings.len(),
        };
        self.result.hold((densities, crossings));
        Ok(result)
    }

    fn edit(
        &mut self,
        request: &NativeVoxelBodyEditRequest,
    ) -> Result<NativeVoxelBodyEditResult, CsharpEngineServicesError> {
        // SAFETY: the generated caller keeps the request's arrays for the call.
        let (cells, brushes, resistances, scorches, impulses, shatters, jolts) = unsafe {
            (
                borrowed_slice(request.cells, request.cells_len, "voxel body cells")?,
                borrowed_slice(request.brushes, request.brushes_len, "voxel body brushes")?,
                borrowed_slice(
                    request.resistances,
                    request.resistances_len,
                    "voxel body resistances",
                )?,
                borrowed_slice(
                    request.scorches,
                    request.scorches_len,
                    "voxel body scorches",
                )?,
                borrowed_slice(
                    request.impulses,
                    request.impulses_len,
                    "voxel body impulses",
                )?,
                borrowed_slice(
                    request.shatters,
                    request.shatters_len,
                    "voxel body shatters",
                )?,
                borrowed_slice(request.jolts, request.jolts_len, "voxel body jolts")?,
            )
        };
        let Some(id) = self.named(request.body.value)? else {
            return Ok(NativeVoxelBodyEditResult {
                body: request.body,
                ..self.receipt(None)
            });
        };
        let handle = self.follow(id);
        let Some(body) = self.bodies.get(id) else {
            return Err(refused("a voxel body went while it was being hit"));
        };
        let (stands, before) = (body.pose(), native_state(body.state()));
        // What flies off looks as the body does: one not shown throws nothing.
        // SAFETY: the generated caller keeps the request's arrays for the call.
        let flight = unsafe {
            Flight::asked(
                request.debris,
                sibling(self.spatial).map_or(debris::SETTINGS, |spatial| spatial.debris),
                request.debris_matters,
                request.debris_matters_len,
            )?
        };
        let flight = flight
            .zip(self.presentations.shown(id))
            .map(|(flight, drawn)| {
                let grid = Grid {
                    drawn: Drawn::Body(drawn),
                    pose: stands,
                    cell_size: body.cell_size(),
                    texture_origin: body.texture_origin().to_array(),
                };
                (flight, grid)
            });
        let resistances = resistances
            .iter()
            .map(|row| Ok((slot(row.material_slot)?, row.resistance)))
            .collect::<Result<Vec<_>, CsharpEngineServicesError>>()?;
        let scorches = scorches
            .iter()
            .map(|row| {
                Ok(VoxelScorch {
                    slot: slot(row.material_slot)?,
                    variant: variant(row.variant)?,
                    to_slot: slot(row.to_material_slot)?,
                    to_variant: variant(row.to_variant)?,
                })
            })
            .collect::<Result<Vec<_>, CsharpEngineServicesError>>()?;
        let cells = cells
            .iter()
            .map(|row| Ok((cell(row.cell), value(row.material_slot, row.state)?)))
            .collect::<Result<Vec<_>, CsharpEngineServicesError>>()?;
        let shatters = shatters
            .iter()
            .map(|row| {
                Ok(VoxelShatter {
                    slot: slot(row.material_slot)?,
                    shard: f64::from(row.shard),
                    reach: f64::from(row.reach),
                })
            })
            .collect::<Result<Vec<_>, CsharpEngineServicesError>>()?;
        let started = Instant::now();
        let brushes: Vec<_> = brushes.iter().map(|row| brush(row, stands)).collect();
        let jolts: Vec<_> = (jolts.iter())
            .map(|row| VoxelJolt {
                center: stands.to_local(world(row.point)),
                strength: row.strength,
                reach: f64::from(row.reach),
            })
            .collect();
        let edit = self.bodies.edit(
            id,
            &VoxelBodyBatch {
                cells: &cells,
                brushes: &brushes,
                resistances: &resistances,
                scorches: &scorches,
                shatters: &shatters,
                jolts: &jolts,
                pieces: if request.split {
                    VoxelPieces::Split {
                        rubble_below: request.rubble_below,
                    }
                } else {
                    VoxelPieces::Keep
                },
            },
        );
        let deciding = started.elapsed();
        // What comes off flies from the nearest of these.
        let burst = Burst {
            from: (brushes.iter().map(|brush| brush.center))
                .chain(jolts.iter().map(|jolt| jolt.center))
                .map(|center| stands.to_world(center))
                .collect(),
            speed: f64::from(request.burst),
        };
        if let Some((edit, surface)) = edit.as_ref().zip(self.surfaces.get(&id).cloned()) {
            let pieces = edit
                .children
                .iter()
                .map(|child| (child.id, surface.clone()));
            self.surfaces.extend(pieces);
            if edit.after.is_none() {
                self.surfaces.remove(&id);
            }
        }
        if let Some((edit, (flight, grid))) = edit.as_ref().zip(flight) {
            // SAFETY: as above.
            let hits = unsafe {
                borrowed_slice(
                    request.debris_hits,
                    request.debris_hits_len,
                    "voxel body debris hits",
                )?
            };
            let hits = Hits::of(&cells, &brushes, hits, grid.cell_size);
            self.throw(edit, handle, flight, grid, &hits);
        }
        let mut rows = edit.as_ref().map(Receipt::new);
        let mut physics = Duration::ZERO;
        if let (Some(handle), Some(dynamics)) = (handle, sibling(self.dynamics)) {
            let started = Instant::now();
            let mut reached = vec![(id, handle)];
            if let (Some(edit), Some(rows)) = (&edit, &mut rows) {
                for (row, rubble) in rows.rubble.iter_mut().zip(&edit.rubble) {
                    let local = stands.to_local(rubble.center);
                    let mut velocity = dynamics.velocity_at(handle, local);
                    if let Some(more) = burst.at(rubble.center) {
                        velocity = std::array::from_fn(|axis| velocity[axis] + more[axis]);
                    }
                    row.velocity = narrow(velocity);
                }
                let children =
                    dynamics.edit_voxel_body(handle, edit, &self.bodies, &self.surfaces)?;
                for (row, handle) in rows.pieces.iter_mut().zip(children) {
                    row.dynamics_body.value = handle;
                    dynamics.throw_voxel_body(handle, |center| burst.at(center))?;
                    reached.push((VoxelBodyId(row.body.value), handle));
                }
                self.bound.extend(reached.iter().copied());
                if edit.after.is_none() {
                    self.bound.remove(&id);
                    reached.remove(0);
                }
            }
            for impulse in impulses {
                if let Some(handle) = self.pushed(&reached, impulse) {
                    dynamics.push_voxel_body(handle, impulse)?;
                }
            }
            physics = started.elapsed();
        }
        let result = NativeVoxelBodyEditResult {
            body: request.body,
            changed: edit.is_some(),
            before,
            after: edit.as_ref().map_or(before, |edit| {
                edit.after
                    .map_or_else(NativeVoxelBodyState::default, native_state)
            }),
            scorched_count: edit.as_ref().map_or(0, |edit| edit.painted_count),
            edit_microseconds: deciding.as_secs_f32() * 1e6,
            physics_microseconds: physics.as_secs_f32() * 1e6,
            ..self.receipt(rows)
        };
        if let Some(edit) = edit {
            if edit.after.is_none() {
                self.place_awake.remove(&id);
            }
            self.note_place_body(id);
            for child in &edit.children {
                self.note_place_body(child.id);
            }
            let children = edit.children.iter();
            self.parted.extend(
                children.map(|child| (child.id, Parent::Body(id, child.offset.to_array()))),
            );
            self.presentations.edited(edit);
        }
        Ok(result)
    }

    /// Have what `edit` destroyed, or let go too small to be a body, fly off.
    fn throw(
        &mut self,
        edit: &VoxelBodyEdit,
        handle: Option<u64>,
        flight: Flight,
        grid: Grid,
        hits: &Hits,
    ) {
        // It was beside the hit, and all of it goes.
        let rubble: Vec<_> = (edit.rubble.iter())
            .map(|rubble| NativeVoxelDebrisHit {
                share: 1.0,
                speed: CRUMBLES,
                ..hits.beside(rubble.occupied)
            })
            .collect();
        let gone: Vec<_> = (edit.vacated.iter())
            .filter_map(|gone| {
                let hit = match gone.to {
                    VacatedTo::Destroyed => hits.of_cut(gone.cut),
                    VacatedTo::Rubble(index) => rubble[index as usize],
                    VacatedTo::Child(_) => return None,
                };
                Some(Gone {
                    cell: gone.cell.to_array().map(i64::from),
                    value: gone.before,
                    hit,
                })
            })
            .filter(|gone| gone.hit.share > 0.0)
            .collect();
        let dynamics = sibling(self.dynamics).zip(handle);
        let body = self.bodies.get(edit.body);
        let dims = [edit.dims.x(), edit.dims.y(), edit.dims.z()].map(i64::from);
        let thrown = flight.throw(
            grid,
            &gone,
            |cell| {
                let local = cell.map(|along| (along as f64 + 0.5) * grid.cell_size);
                (dynamics.as_ref()).map_or([0.0; 3], |(dynamics, handle)| {
                    dynamics.velocity_at(*handle, local)
                })
            },
            |cell| {
                let outside = (0..3).any(|axis| cell[axis] < 0 || cell[axis] >= dims[axis]);
                let [x, y, z] = cell.map(|along| along as u32);
                outside
                    || body.is_none_or(|body| !body.solid().contains(LocalVoxelCoord::new(x, y, z)))
            },
        );
        self.thrown.extend(thrown.map(|mut thrown| {
            thrown.shifted = self.presentations.shifted();
            thrown
        }));
    }

    /// Which of the bodies an edit left takes an impulse: the one with a cell
    /// nearest its point. One that support holds has to be a cell nearer than a
    /// free one, so a shot between a stump and the piece it cut off moves the
    /// piece.
    fn pushed(
        &self,
        reached: &[(VoxelBodyId, u64)],
        impulse: &NativeVoxelBodyImpulse,
    ) -> Option<u64> {
        if let &[(_, only)] = reached {
            return Some(only);
        }
        let [x, y, z] = wide(impulse.point);
        let apart = |&(id, handle): &(VoxelBodyId, u64)| {
            let body = self.bodies.get(id)?;
            let (_, apart) = body.nearest_cell(body.pose().to_local(WorldPos::new(x, y, z)))?;
            let held = match body.state().motion() {
                VoxelBodyMotion::Fixed => body.cell_size(),
                VoxelBodyMotion::Moving => 0.0,
            };
            Some((apart + held, handle))
        };
        reached
            .iter()
            .filter_map(apart)
            .min_by(|(a, _), (b, _)| a.total_cmp(b))
            .map(|(_, handle)| handle)
    }

    /// Lends `rows` to the product; none for a batch that changed nothing.
    fn receipt(&mut self, rows: Option<Receipt>) -> NativeVoxelBodyEditResult {
        let rows = rows.unwrap_or_default();
        let result = NativeVoxelBodyEditResult {
            pieces: rows.pieces.as_ptr(),
            pieces_len: rows.pieces.len(),
            rubble: rows.rubble.as_ptr(),
            rubble_len: rows.rubble.len(),
            rubble_materials: rows.rubble_materials.as_ptr(),
            rubble_materials_len: rows.rubble_materials.len(),
            destroyed: rows.destroyed.as_ptr(),
            destroyed_len: rows.destroyed.len(),
            regions: rows.regions.as_ptr(),
            regions_len: rows.regions.len(),
            body: NativeVoxelBodyReference::default(),
            changed: false,
            before: NativeVoxelBodyState::default(),
            after: NativeVoxelBodyState::default(),
            destroyed_count: rows.destroyed.iter().map(|row| row.count).sum(),
            scorched_count: 0,
            edit_microseconds: 0.0,
            physics_microseconds: 0.0,
        };
        self.result.hold(rows);
        result
    }
}

/// How what comes off a body leaves it.
struct Burst {
    from: Vec<WorldPos>,
    /// Metres per second.
    speed: f64,
}

impl Burst {
    /// The velocity something with its middle here gets of it.
    fn at(&self, middle: WorldPos) -> Option<[f64; 3]> {
        let away = |from: &WorldPos| [middle.x - from.x, middle.y - from.y, middle.z - from.z];
        let length = |away: &[f64; 3]| away.iter().map(|part| part * part).sum::<f64>().sqrt();
        let nearest = (self.from.iter())
            .map(away)
            .map(|away| (length(&away), away))
            .min_by(|(one, _), (other, _)| one.total_cmp(other));
        let (length, away) = nearest.filter(|&(length, _)| self.speed > 0.0 && length > 0.0)?;
        Some(away.map(|part| part / length * self.speed))
    }
}

/// The rows a receipt lends.
#[derive(Default)]
struct Receipt {
    pieces: Vec<NativeVoxelBodyPiece>,
    rubble: Vec<NativeVoxelBodyRubble>,
    rubble_materials: Vec<NativeVoxelBodyMaterialCount>,
    destroyed: Vec<NativeVoxelBodyMaterialCount>,
    regions: Vec<NativeVoxelBodyRegion>,
}

impl Receipt {
    fn new(edit: &VoxelBodyEdit) -> Self {
        let count = |(value, count)| NativeVoxelBodyMaterialCount {
            value: native_value(value),
            count,
        };
        let mut destroyed = BTreeMap::new();
        for vacated in &edit.vacated {
            if vacated.to == VacatedTo::Destroyed {
                *destroyed.entry(vacated.value).or_insert(0) += 1;
            }
        }
        let mut rubble_materials = Vec::new();
        let rubble = edit
            .rubble
            .iter()
            .map(|rubble| {
                let first = rubble_materials.len() as u32;
                rubble_materials.extend(rubble.materials.iter().copied().map(count));
                NativeVoxelBodyRubble {
                    center: point(rubble.center),
                    velocity: NativeVec3::default(),
                    occupied: native_region(rubble.occupied),
                    solid_count: rubble.solid_count,
                    first_material: first,
                    material_count: rubble.materials.len() as u32,
                }
            })
            .collect();
        Self {
            pieces: edit
                .children
                .iter()
                .map(|child| NativeVoxelBodyPiece {
                    body: NativeVoxelBodyReference { value: child.id.0 },
                    offset: native_cell(child.offset),
                    size: native_size(child.dims),
                    transform: native_pose(child.pose),
                    state: native_state(child.state),
                    dynamics_body: NativeDynamicsBodyReference::default(),
                })
                .collect(),
            rubble,
            rubble_materials,
            destroyed: destroyed.into_iter().map(count).collect(),
            regions: edit
                .changed_regions(REGION_CELLS)
                .into_iter()
                .map(native_region)
                .collect(),
        }
    }
}

fn slot(value: u32) -> Result<u16, CsharpEngineServicesError> {
    u16::try_from(value).map_err(|_| refused(format!("material slot {value} is past 65535")))
}

fn variant(value: u32) -> Result<u16, CsharpEngineServicesError> {
    u16::try_from(value)
        .ok()
        .filter(|&variant| variant <= VoxelState::MAX_RAW >> 2)
        .ok_or_else(|| {
            refused(format!(
                "cell variant {value} is past {}",
                VoxelState::MAX_RAW >> 2
            ))
        })
}

/// A cell's value from its slot and state; slot 0 is empty whatever its state.
pub(crate) fn value(slot_value: u32, state: u32) -> Result<VoxelValue, CsharpEngineServicesError> {
    let slot = slot(slot_value)?;
    let state = u16::try_from(state)
        .ok()
        .and_then(VoxelState::from_raw)
        .ok_or_else(|| {
            refused(format!(
                "cell state {state} is past {}",
                VoxelState::MAX_RAW
            ))
        })?;
    Ok(match slot {
        0 => VoxelValue::EMPTY,
        slot => VoxelValue::solid(VoxelMaterialId::new(slot)).with_state(state),
    })
}

fn native_value(value: VoxelValue) -> NativeVoxelBodyCellValue {
    NativeVoxelBodyCellValue {
        material_slot: value.material().map_or(0, |slot| slot.raw().into()),
        state: value.state().raw().into(),
    }
}

fn cell(value: NativeVoxelBodyCell) -> LocalVoxelCoord {
    LocalVoxelCoord::new(value.x, value.y, value.z)
}

fn native_cell(value: LocalVoxelCoord) -> NativeVoxelBodyCell {
    NativeVoxelBodyCell {
        x: value.x,
        y: value.y,
        z: value.z,
    }
}

fn native_size(value: ChunkDims) -> NativeVoxelBodyCell {
    NativeVoxelBodyCell {
        x: value.x(),
        y: value.y(),
        z: value.z(),
    }
}

fn native_region(value: LocalVoxelRegion) -> NativeVoxelBodyRegion {
    NativeVoxelBodyRegion {
        min: native_cell(value.min),
        max: native_cell(value.max),
    }
}

/// The cells of some boxes in a grid.
fn within(
    regions: &[NativeVoxelBodyRegion],
    dims: ChunkDims,
) -> impl Iterator<Item = LocalVoxelCoord> + '_ {
    let [x, y, z] = dims.to_array();
    regions.iter().flat_map(move |region| {
        let max = region.max;
        let max = LocalVoxelCoord::new(max.x.min(x), max.y.min(y), max.z.min(z));
        LocalVoxelRegion::new(cell(region.min), max).iter()
    })
}

/// Joins each box to the one before it where the two make one that is longer
/// along `axis`.
fn joined(boxes: Vec<LocalVoxelRegion>, axis: usize) -> Vec<LocalVoxelRegion> {
    let mut all: Vec<LocalVoxelRegion> = Vec::new();
    for next in boxes {
        if let Some(last) = all.last_mut() {
            let (min, max) = (last.min.to_array(), last.max.to_array());
            let (from, to) = (next.min.to_array(), next.max.to_array());
            let beside = |at: usize| match at == axis {
                true => max[at] == from[at],
                false => (min[at], max[at]) == (from[at], to[at]),
            };
            if (0..3).all(beside) {
                last.max = next.max;
                continue;
            }
        }
        all.push(next);
    }
    all
}

fn native_state(state: VoxelBodyState) -> NativeVoxelBodyState {
    NativeVoxelBodyState {
        present: true,
        moving: state.motion() == VoxelBodyMotion::Moving,
        solid_count: state.solid_count,
        support_count: state.support_count,
        occupied: state.occupied.map_or_else(Default::default, native_region),
        pose_revision: state.revisions.pose,
        material_revision: state.revisions.material,
        occupancy_revision: state.revisions.occupancy,
    }
}

fn wide(value: NativeVec3) -> [f64; 3] {
    [value.x, value.y, value.z].map(f64::from)
}

fn world(value: NativeVec3) -> WorldPos {
    let [x, y, z] = wide(value);
    WorldPos::new(x, y, z)
}

fn narrow([x, y, z]: [f64; 3]) -> NativeVec3 {
    NativeVec3 {
        x: x as f32,
        y: y as f32,
        z: z as f32,
    }
}

fn point(value: WorldPos) -> NativeVec3 {
    narrow([value.x, value.y, value.z])
}

/// A rotation of unit length; a zero one is no rotation.
fn rotation(value: NativeQuat) -> [f64; 4] {
    let value = [value.x, value.y, value.z, value.w].map(f64::from);
    let length = value.iter().map(|part| part * part).sum::<f64>().sqrt();
    if length > 0.0 {
        value.map(|part| part / length)
    } else {
        VoxelBodyPose::IDENTITY.rotation
    }
}

/// Where a body stands. A place that is not finite would leave every cell of it
/// nowhere, so it is refused.
fn pose(value: NativeTransform) -> Result<VoxelBodyPose, CsharpEngineServicesError> {
    let [x, y, z] = wide(value.translation);
    let rotation = rotation(value.rotation);
    if ![x, y, z]
        .iter()
        .chain(&rotation)
        .all(|part| part.is_finite())
    {
        return Err(refused("a voxel body's transform was not finite"));
    }
    Ok(VoxelBodyPose {
        translation: WorldPos::new(x, y, z),
        rotation,
    })
}

fn native_pose(value: VoxelBodyPose) -> NativeTransform {
    let [x, y, z, w] = value.rotation.map(|part| part as f32);
    NativeTransform {
        translation: point(value.translation),
        rotation: NativeQuat { x, y, z, w },
        scale: NativeVec3 {
            x: 1.0,
            y: 1.0,
            z: 1.0,
        },
    }
}

/// A brush in the frame of a body standing at `stands`.
fn brush(row: &NativeVoxelBodyBrush, stands: VoxelBodyPose) -> VoxelBrush {
    let brush = VoxelBrush {
        center: wide(row.center),
        shape: match row.shape {
            NativeVoxelBodyBrushShape::Sphere => VoxelBrushShape::Sphere {
                radius: f64::from(row.radius),
            },
            NativeVoxelBodyBrushShape::Box => VoxelBrushShape::Box {
                half_extents: wide(row.half_extents),
                rotation: rotation(row.rotation),
            },
        },
        power: (row.power >= 0.0).then_some(row.power),
        scorch: Some(f64::from(row.scorch)),
    };
    match row.space {
        NativeVoxelBodySpace::World => brush.into_body(stands),
        NativeVoxelBodySpace::Body => brush,
    }
}

pub(crate) fn api(bridge: &mut RuntimeVoxelBodiesBridge) -> NativeVoxelBodiesApi {
    NativeVoxelBodiesApi {
        context: (bridge as *mut RuntimeVoxelBodiesBridge).cast(),
        create,
        detach: scene::detach,
        settle: scene::settle,
        take,
        destroy,
        set_pose,
        bind,
        take_dynamics_body,
        set_properties,
        edit,
        let_go: scene::let_go,
        listen_for_blows: blows::listen_for_blows,
        read_blows: blows::read_blows,
        read_rests: blows::read_rests,
        read,
        read_cell,
        read_cells,
        read_support,
        read_surface,
        create_presentation: presentation::create_presentation,
        destroy_presentation: presentation::destroy_presentation,
        update_presentation: presentation::update_presentation,
        show: presentation::show,
        read_presentation: presentation::read_presentation,
        open_model: model::open_model,
        destroy_model: model::destroy_model,
        set_model_slots: model::set_model_slots,
        read_model: model::read_model,
        place: model::place,
        restore: model::restore,
    }
}

unsafe extern "C" fn create(
    context: *mut c_void,
    request: *const NativeVoxelBodyCreateRequest,
    result: *mut NativeVoxelBodyHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.create(&*request),
    )
}

unsafe extern "C" fn take(
    context: *mut c_void,
    body: NativeVoxelBodyReference,
    result: *mut NativeVoxelBodyHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.take(body),
    )
}

unsafe extern "C" fn destroy(
    context: *mut c_void,
    body: NativeVoxelBodyHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.destroy(body),
    )
}

unsafe extern "C" fn set_pose(
    context: *mut c_void,
    request: NativeVoxelBodyPoseRequest,
    readout: *mut NativeVoxelBodyReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.set_pose(request),
    )
}

unsafe extern "C" fn bind(
    context: *mut c_void,
    request: *const NativeVoxelBodyBindRequest,
    result: *mut NativeDynamicsBodyHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| {
            let request = &*request;
            let weights =
                borrowed_slice(request.weights, request.weights_len, "voxel body weights")?;
            bridge.bind(request, weights)
        },
    )
}

unsafe extern "C" fn take_dynamics_body(
    context: *mut c_void,
    body: NativeVoxelBodyReference,
    result: *mut NativeDynamicsBodyHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.take_dynamics_body(body),
    )
}

unsafe extern "C" fn set_properties(
    context: *mut c_void,
    request: *const NativeVoxelBodyPropertiesRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.set_properties(&*request),
    )
}

unsafe extern "C" fn edit(
    context: *mut c_void,
    request: *const NativeVoxelBodyEditRequest,
    result: *mut NativeVoxelBodyEditResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.edit(&*request),
    )
}

unsafe extern "C" fn read(
    context: *mut c_void,
    body: NativeVoxelBodyReference,
    readout: *mut NativeVoxelBodyReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.read(body),
    )
}

unsafe extern "C" fn read_cell(
    context: *mut c_void,
    request: NativeVoxelBodyCellReadRequest,
    result: *mut NativeVoxelBodyCellValue,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.read_cell(request),
    )
}

unsafe extern "C" fn read_cells(
    context: *mut c_void,
    body: NativeVoxelBodyReference,
    result: *mut NativeVoxelBodyCellsResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.read_cells(body),
    )
}

unsafe extern "C" fn read_support(
    context: *mut c_void,
    body: NativeVoxelBodyReference,
    result: *mut NativeVoxelBodySupportResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.read_support(body),
    )
}

unsafe extern "C" fn read_surface(
    context: *mut c_void,
    body: NativeVoxelBodyReference,
    result: *mut NativeVoxelBodySurfaceResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.read_surface(body),
    )
}
