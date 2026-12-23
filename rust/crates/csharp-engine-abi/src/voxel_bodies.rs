use std::ffi::c_void;

use crate::*;

/// A destructible voxel object the product owns: a small dense grid of cells
/// with a pose. Disposing it takes away everything the Engine holds for it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelBodyHandle {
    pub value: u64,
}

/// Names a voxel body without owning it, as a hit or an edit's piece does.
/// Identities are never used again. A body whose last cell went, or that was
/// disposed, is still named by its reference and reads as not present.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelBodyReference {
    pub value: u64,
}

/// A cell of a body's grid, or a number of cells along each axis. Cell
/// `(0, 0, 0)` is at the grid's minimum corner, and a body's cells keep their
/// addresses through every edit.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelBodyCell {
    pub x: u32,
    pub y: u32,
    pub z: u32,
}

/// The cells from `min` up to and not including `max`, along each axis.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelBodyRegion {
    pub min: NativeVoxelBodyCell,
    pub max: NativeVoxelBodyCell,
}

/// What fills a cell: a material slot and a cell state (`VoxelCellState`), as
/// in a voxel scene. Slot 0 is an empty cell.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelBodyCellValue {
    pub material_slot: u32,
    pub state: u32,
}

/// A body authored cell by cell. `material_slots` has one slot for each cell
/// of `size`, x fastest, then y, then z, and 0 for an empty one; `states` has
/// one state for each, or none. `cell_size` is a cell's edge in metres.
///
/// The body's position is its grid's minimum corner, and the middle of cell
/// `(x, y, z)` is `(x + 0.5, y + 0.5, z + 0.5) * cell_size` from it before the
/// body is turned. `transform` has no scale.
///
/// The solid cells in `support_cells` hold the body in place: it is fixed while one
/// of them is left. Those in `protected_cells` survive every brush.
/// `texture_origin` is the cell of a wider grid that cell `(0, 0, 0)` lines its
/// textures up with.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyCreateRequest {
    pub size: NativeVoxelBodyCell,
    pub cell_size: f64,
    pub transform: NativeTransform,
    pub material_slots: *const u32,
    pub material_slots_len: usize,
    pub states: *const u32,
    pub states_len: usize,
    pub support_cells: *const NativeVoxelBodyRegion,
    pub support_cells_len: usize,
    pub protected_cells: *const NativeVoxelBodyRegion,
    pub protected_cells_len: usize,
    pub texture_origin: NativeVoxelAddress,
}

/// Moves a body to `transform`, which has no scale.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeVoxelBodyPoseRequest {
    pub body: NativeVoxelBodyReference,
    pub transform: NativeTransform,
}

/// What a brush's position and rotation are given in.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeVoxelBodySpace {
    #[default]
    World = 0,
    /// The body's own frame, in metres from its grid's minimum corner.
    Body = 1,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeVoxelBodyBrushShape {
    /// The cells whose middle is within `radius` of `center`.
    #[default]
    Sphere = 0,
    /// The cells whose middle is in a box about `center`, `half_extents` from
    /// it to each face, turned by `rotation`.
    Box = 1,
}

/// One hit. It removes the cells it covers whose resistance is at most
/// `power`; a negative power removes none. It scorches the cells left within
/// `scorch` metres of its shape; at zero those it covers and could not remove,
/// and a negative one scorches none. A zero `rotation` is no rotation.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeVoxelBodyBrush {
    pub space: NativeVoxelBodySpace,
    pub shape: NativeVoxelBodyBrushShape,
    pub center: NativeVec3,
    pub radius: f32,
    pub half_extents: NativeVec3,
    pub rotation: NativeQuat,
    pub power: f32,
    pub scorch: f32,
}

/// How hard a material slot is to remove. A slot without one gives way to any
/// brush that cuts.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeVoxelBodyResistance {
    pub material_slot: u32,
    pub resistance: f32,
}

/// What scorching a material looks like; a material without a rule does not
/// scorch. A rule for variant 0 also covers the slot's variants that have no
/// rule of their own and that no rule gives. A cell keeps its quarter turns.
/// With the slot it had, a scorched cell only looks different and resists as
/// before; naming another slot changes its material.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelBodyScorch {
    pub material_slot: u32,
    pub variant: u32,
    pub to_material_slot: u32,
    pub to_variant: u32,
}

/// Every hit that lands on a body at once, with the product's rules for them.
///
/// All the brushes cut against the body as it was, so their order does not
/// matter. What is left is scorched next. With `split`, the pieces are found
/// last, once for the whole batch: cells hold together by their faces. Every
/// piece with a support cell stays in the body. When the body has no support
/// left its largest piece stays, and the others become bodies of their own, or
/// rubble when they have fewer than `rubble_below` cells. Without `split` loose
/// cells stay in the body until a batch that splits.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyEditRequest {
    pub body: NativeVoxelBodyReference,
    pub brushes: *const NativeVoxelBodyBrush,
    pub brushes_len: usize,
    pub resistances: *const NativeVoxelBodyResistance,
    pub resistances_len: usize,
    pub scorches: *const NativeVoxelBodyScorch,
    pub scorches_len: usize,
    pub split: bool,
    pub rubble_below: u32,
}

/// A body at one moment. The three revisions go up when it moves, when a cell
/// changes its look or material, and when a cell leaves.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelBodyState {
    /// False once its last cell went or it was disposed; the rest is zero.
    pub present: bool,
    /// Whether nothing holds it: it has no support cell left.
    pub moving: bool,
    pub solid_count: u32,
    pub support_count: u32,
    /// The smallest region with every solid cell.
    pub occupied: NativeVoxelBodyRegion,
    pub pose_revision: u64,
    pub material_revision: u64,
    pub occupancy_revision: u64,
}

/// A piece that came loose as a body of its own. Its grid is cropped to its
/// cells: its cell `c` was its parent's `c + offset`, and it stands where those
/// cells were. `VoxelBodies.Take` gives the product its handle; until then the
/// Engine keeps it like any other body.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeVoxelBodyPiece {
    pub body: NativeVoxelBodyReference,
    pub offset: NativeVoxelBodyCell,
    pub size: NativeVoxelBodyCell,
    pub transform: NativeTransform,
    pub state: NativeVoxelBodyState,
}

/// How many cells of one value left.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelBodyMaterialCount {
    pub value: NativeVoxelBodyCellValue,
    pub count: u32,
}

/// A fragment too small to be a body. It is gone from the Engine; the product
/// decides what becomes of it. `center` is the middle of its cells in the
/// world, `occupied` the region they had in the body, and its materials are the
/// `material_count` rows of the result's `rubble_materials` from
/// `first_material`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeVoxelBodyRubble {
    pub center: NativeVec3,
    pub occupied: NativeVoxelBodyRegion,
    pub solid_count: u32,
    pub first_material: u32,
    pub material_count: u32,
}

/// What a batch did. Every cell the body had is still in it, in a piece, in
/// rubble or counted in `destroyed`. `regions` are the parts of the body's grid
/// with a changed cell, at most one in each 16-cell block, so hits far apart
/// stay apart. Borrowed until the next VoxelBodies call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyEditResult {
    pub pieces: *const NativeVoxelBodyPiece,
    pub pieces_len: usize,
    pub rubble: *const NativeVoxelBodyRubble,
    pub rubble_len: usize,
    pub rubble_materials: *const NativeVoxelBodyMaterialCount,
    pub rubble_materials_len: usize,
    pub destroyed: *const NativeVoxelBodyMaterialCount,
    pub destroyed_len: usize,
    pub regions: *const NativeVoxelBodyRegion,
    pub regions_len: usize,
    pub body: NativeVoxelBodyReference,
    /// False when no cell left or changed.
    pub changed: bool,
    pub before: NativeVoxelBodyState,
    /// Not present when no cell was left in the body, which is then gone.
    pub after: NativeVoxelBodyState,
    pub destroyed_count: u32,
    pub scorched_count: u32,
    /// Time spent deciding the edit and changing the bodies' cells.
    pub edit_microseconds: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeVoxelBodyReadout {
    pub state: NativeVoxelBodyState,
    pub size: NativeVoxelBodyCell,
    pub cell_size: f64,
    pub transform: NativeTransform,
    pub texture_origin: NativeVoxelAddress,
}

/// Every cell of a body's grid, x fastest, then y, then z; none for a body that
/// is gone. Borrowed until the next VoxelBodies call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyCellsResult {
    pub cells: *const NativeVoxelBodyCellValue,
    pub cells_len: usize,
}

pub type NativeCreateVoxelBody = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeVoxelBodyCreateRequest,
    result: *mut NativeVoxelBodyHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeTakeVoxelBody = unsafe extern "C" fn(
    context: *mut c_void,
    body: NativeVoxelBodyReference,
    result: *mut NativeVoxelBodyHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeDestroyVoxelBody = unsafe extern "C" fn(
    context: *mut c_void,
    body: NativeVoxelBodyHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetVoxelBodyPose = unsafe extern "C" fn(
    context: *mut c_void,
    request: NativeVoxelBodyPoseRequest,
    readout: *mut NativeVoxelBodyReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeEditVoxelBody = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeVoxelBodyEditRequest,
    result: *mut NativeVoxelBodyEditResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadVoxelBody = unsafe extern "C" fn(
    context: *mut c_void,
    body: NativeVoxelBodyReference,
    readout: *mut NativeVoxelBodyReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadVoxelBodyCells = unsafe extern "C" fn(
    context: *mut c_void,
    body: NativeVoxelBodyReference,
    result: *mut NativeVoxelBodyCellsResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

/// Voxel bodies: destructible objects made of cells. The product creates them,
/// lands batches of hits on them and says what its materials resist; the Engine
/// keeps their cells, finds the pieces that come loose and gives each its own
/// identity.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodiesApi {
    pub context: *mut c_void,
    pub create: NativeCreateVoxelBody,
    /// Gives the product the handle of a piece an edit made.
    pub take: NativeTakeVoxelBody,
    pub destroy: NativeDestroyVoxelBody,
    pub set_pose: NativeSetVoxelBodyPose,
    pub edit: NativeEditVoxelBody,
    pub read: NativeReadVoxelBody,
    pub read_cells: NativeReadVoxelBodyCells,
}
