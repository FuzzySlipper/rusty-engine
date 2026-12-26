//! Cube objects: furniture and other things of small cubes that a game places
//! from one file as voxel bodies.

use std::ffi::c_void;

use crate::*;

/// A cube object's file, opened. Every body placed from it shares its cells, its
/// mesh, its shape and its mass until something changes that body. Disposing it
/// leaves the bodies as they are.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelBodyModelHandle {
    pub value: u64,
}

/// Opens a `.cubeobject` of product content, which `rusty asset cube-objects`
/// makes of a model from the Voxel Lab. Its surfaces have the material slots 1,
/// 2, 3 and so on until `SetModelSlots` gives them the game's.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyModelOpenRequest {
    pub path: NativeUtf8Slice,
}

/// The material slot of each of a model's surfaces, in their order. What was
/// placed before keeps the slots it has.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyModelSlotsRequest {
    pub model: NativeVoxelBodyModelHandle,
    pub slots: *const u32,
    pub slots_len: usize,
}

/// What an object's origin lies on. A wall is to the north of it, at its -z.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeVoxelBodyModelStands {
    #[default]
    Floor = 0,
    Wall = 1,
    Ceiling = 2,
}

/// A material by the name the model's author gave it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyModelSurface {
    pub name: NativeUtf8Slice,
}

/// A part of an object that is a body of its own: all that is glued together, a
/// lid on its hinge, a jug that stands on a shelf. Part 0 holds the others.
/// Places are in metres from the object's origin.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyModelPart {
    /// Empty for what is glued together.
    pub name: NativeUtf8Slice,
    pub size: NativeVoxelBodyCell,
    /// Where its grid's first corner is.
    pub corner: NativeVec3,
    pub solid_count: u32,
    /// How many of its cells hold it to the wall, the ceiling or the floor.
    pub support_count: u32,
    pub hinged: bool,
    /// The part it hangs on.
    pub hinge_part: u32,
    pub hinge_pivot: NativeVec3,
    pub hinge_axis: NativeVec3,
    /// How far it turns about the axis by the right hand, in radians from how it
    /// was drawn.
    pub hinge_min: f32,
    pub hinge_max: f32,
    /// What resists its turning, in newton metre seconds a radian.
    pub hinge_drag: f32,
}

/// A lamp on an object. It is out once half of its `cell_count` cells have gone,
/// which are those with one of its values in `LampCells`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyModelLamp {
    pub name: NativeUtf8Slice,
    pub part: u32,
    /// Metres from the object's origin.
    pub position: NativeVec3,
    /// Linear.
    pub color: NativeVec3,
    pub candela: f32,
    pub reach: f32,
    /// It shines along `aim` in a cone `angle` radians across, and not all round.
    pub aimed: bool,
    pub aim: NativeVec3,
    pub angle: f32,
    pub cell_count: u32,
}

/// What a lamp's cells are while it shines, and what they turn to when it is
/// out, which may be the same.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelBodyModelLampCell {
    pub lamp: u32,
    pub shines: NativeVoxelBodyCellValue,
    pub spent: NativeVoxelBodyCellValue,
}

/// A place on a model for a picture over one side of some of its cells: a label,
/// a poster, a screen. The game says what the picture `shows` names.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyModelPicture {
    pub name: NativeUtf8Slice,
    /// The picture that the model's author gave it.
    pub shows: NativeUtf8Slice,
}

/// What draws a picture on the cells of a slot and variant that a model has for
/// it alone: a material bound to this `face` of them
/// (`NativeVoxelSceneFaceMaterialBinding`), with these `texture_scale` and
/// `texture_offset`, which lay one repeat of its texture over the whole place.
/// Their other faces look like those of `plain_variant`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeVoxelBodyModelPictureFit {
    /// Of the model's pictures, from 0.
    pub picture: u32,
    pub material_slot: u32,
    pub variant: u32,
    pub plain_variant: u32,
    pub face: NativeSpatialFace,
    pub texture_scale: NativeVec2,
    pub texture_offset: NativeVec2,
}

/// All of a model but its cells, with the slots it has now. Borrowed until the
/// next VoxelBodies call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyModelResult {
    pub id: NativeUtf8Slice,
    pub cell_size: f64,
    pub stands: NativeVoxelBodyModelStands,
    pub surfaces: *const NativeVoxelBodyModelSurface,
    pub surfaces_len: usize,
    pub parts: *const NativeVoxelBodyModelPart,
    pub parts_len: usize,
    pub lamps: *const NativeVoxelBodyModelLamp,
    pub lamps_len: usize,
    pub lamp_cells: *const NativeVoxelBodyModelLampCell,
    pub lamp_cells_len: usize,
    pub pictures: *const NativeVoxelBodyModelPicture,
    pub pictures_len: usize,
    pub picture_fits: *const NativeVoxelBodyModelPictureFit,
    pub picture_fits_len: usize,
}

/// Makes a body of one part of a model, where it is when the object's origin is
/// at `transform`, which has no scale. With `loose` nothing holds it, whatever
/// the model says.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyPlaceRequest {
    pub model: NativeVoxelBodyModelHandle,
    pub part: u32,
    pub transform: NativeTransform,
    pub loose: bool,
}

/// Makes a body of what was left of a part of a model, or of a piece of it, as a
/// save has it: `size`, `texture_origin`, `transform` and `cells` are what
/// `Read` and `ReadCells` said of that body. Its glue holds as it did, and
/// `support_cells`, which `ReadSupport` said, hold it in place.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyRestoreRequest {
    pub model: NativeVoxelBodyModelHandle,
    pub part: u32,
    pub size: NativeVoxelBodyCell,
    pub texture_origin: NativeVoxelAddress,
    pub transform: NativeTransform,
    pub cells: *const NativeVoxelBodyCellValue,
    pub cells_len: usize,
    pub support_cells: *const NativeVoxelBodyRegion,
    pub support_cells_len: usize,
}

pub type NativeOpenVoxelBodyModel = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeVoxelBodyModelOpenRequest,
    result: *mut NativeVoxelBodyModelHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeDestroyVoxelBodyModel = unsafe extern "C" fn(
    context: *mut c_void,
    model: NativeVoxelBodyModelHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetVoxelBodyModelSlots = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeVoxelBodyModelSlotsRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadVoxelBodyModel = unsafe extern "C" fn(
    context: *mut c_void,
    model: NativeVoxelBodyModelHandle,
    result: *mut NativeVoxelBodyModelResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativePlaceVoxelBody = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeVoxelBodyPlaceRequest,
    result: *mut NativeVoxelBodyHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeRestoreVoxelBody = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeVoxelBodyRestoreRequest,
    result: *mut NativeVoxelBodyHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;
