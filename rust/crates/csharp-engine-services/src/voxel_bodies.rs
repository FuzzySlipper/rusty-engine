//! Voxel bodies: destructible objects made of cells, which a product creates
//! and lands batches of hits on. `svc_volume::VoxelBodies` holds the cells and
//! commits the edits; this bridge gives the bodies their C# handles and turns
//! each edit's record into the product's receipt.
//!
//! A body's handle is its `VoxelBodyId`, which is never used again. So a
//! reference to a body that is gone is still understood: reading it says that
//! it is not present, and a hit that arrives after the shot that finished it
//! changes nothing.

use std::{collections::BTreeMap, ffi::c_void, time::Instant};

use core_space::{ChunkDims, LocalVoxelCoord, LocalVoxelRegion, VoxelCoord, WorldPos};
use core_voxel::{VoxelMaterialId, VoxelState, VoxelValue};
use csharp_engine_abi::*;
use engine_spatial::{
    VacatedTo, VoxelBodies, VoxelBody, VoxelBodyBatch, VoxelBodyEdit, VoxelBodyId, VoxelBodyMotion,
    VoxelBodyPose, VoxelBodyState, VoxelBrush, VoxelBrushShape, VoxelPieces, VoxelScorch,
};

use crate::{
    composition::borrowed_slice,
    operation_diagnostics::{serve, BorrowedResult},
    CsharpEngineServicesError,
};

/// The block of cells a receipt reports changed bounds in.
const REGION_CELLS: u32 = 16;

fn refused(message: impl Into<String>) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new("CSHARP_VOXEL_BODY", message)
}

#[derive(Default)]
pub(crate) struct RuntimeVoxelBodiesBridge {
    bodies: VoxelBodies,
    result: BorrowedResult,
}

impl RuntimeVoxelBodiesBridge {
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
        let (slots, states, support, protected) = unsafe {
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
        let within = |regions: &[NativeVoxelBodyRegion]| {
            let mut cells = Vec::new();
            for region in regions {
                let max = region.max;
                let max = LocalVoxelCoord::new(max.x.min(x), max.y.min(y), max.z.min(z));
                cells.extend(LocalVoxelRegion::new(cell(region.min), max).iter());
            }
            cells
        };
        let origin = request.texture_origin;
        let body = VoxelBody::new(dims, request.cell_size, &values)
            .map_err(|error| refused(error.to_string()))?
            .with_support(within(support))
            .with_protected(within(protected))
            .with_pose(pose(request.transform)?)
            .with_texture_origin(VoxelCoord::new(origin.x, origin.y, origin.z));
        if body.state().solid_count == 0 {
            return Err(refused("a voxel body has at least one solid cell"));
        }
        Ok(NativeVoxelBodyHandle {
            value: self.bodies.insert(body).0,
        })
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
        }
        Ok(())
    }

    fn set_pose(
        &mut self,
        request: NativeVoxelBodyPoseRequest,
    ) -> Result<NativeVoxelBodyReadout, CsharpEngineServicesError> {
        let pose = pose(request.transform)?;
        if let Some(body) = self
            .named(request.body.value)?
            .and_then(|id| self.bodies.get_mut(id))
        {
            body.set_pose(pose);
        }
        self.read(request.body)
    }

    fn read(
        &mut self,
        body: NativeVoxelBodyReference,
    ) -> Result<NativeVoxelBodyReadout, CsharpEngineServicesError> {
        let Some(body) = self.named(body.value)?.and_then(|id| self.bodies.get(id)) else {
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
        })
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

    fn edit(
        &mut self,
        request: &NativeVoxelBodyEditRequest,
    ) -> Result<NativeVoxelBodyEditResult, CsharpEngineServicesError> {
        // SAFETY: the generated caller keeps the request's arrays for the call.
        let (brushes, resistances, scorches) = unsafe {
            (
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
            )
        };
        let named = self.named(request.body.value)?;
        let Some(body) = named.and_then(|id| self.bodies.get(id)) else {
            return Ok(self.receipt(request.body, NativeVoxelBodyState::default(), None, 0.0));
        };
        let (stands, before) = (body.pose(), native_state(body.state()));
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
        let started = Instant::now();
        let brushes: Vec<_> = brushes.iter().map(|row| brush(row, stands)).collect();
        let edit = self.bodies.edit(
            VoxelBodyId(request.body.value),
            &VoxelBodyBatch {
                brushes: &brushes,
                resistances: &resistances,
                scorches: &scorches,
                pieces: if request.split {
                    VoxelPieces::Split {
                        rubble_below: request.rubble_below,
                    }
                } else {
                    VoxelPieces::Keep
                },
            },
        );
        let microseconds = started.elapsed().as_secs_f32() * 1e6;
        Ok(self.receipt(request.body, before, edit.as_ref(), microseconds))
    }

    /// The product's receipt for an edit of a body that was at `before`, or
    /// for a batch that changed nothing.
    fn receipt(
        &mut self,
        body: NativeVoxelBodyReference,
        before: NativeVoxelBodyState,
        edit: Option<&VoxelBodyEdit>,
        edit_microseconds: f32,
    ) -> NativeVoxelBodyEditResult {
        let rows = edit.map_or_else(Receipt::default, Receipt::new);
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
            body,
            changed: edit.is_some(),
            before,
            after: edit.map_or(before, |edit| {
                edit.after
                    .map_or_else(NativeVoxelBodyState::default, native_state)
            }),
            destroyed_count: rows.destroyed.iter().map(|row| row.count).sum(),
            scorched_count: edit.map_or(0, |edit| edit.repainted.len() as u32),
            edit_microseconds,
        };
        self.result.hold(rows);
        result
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
fn value(slot_value: u32, state: u32) -> Result<VoxelValue, CsharpEngineServicesError> {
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

fn point(value: WorldPos) -> NativeVec3 {
    NativeVec3 {
        x: value.x as f32,
        y: value.y as f32,
        z: value.z as f32,
    }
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
        take,
        destroy,
        set_pose,
        edit,
        read,
        read_cells,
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
