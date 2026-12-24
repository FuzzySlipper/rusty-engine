use std::ffi::c_void;

use crate::*;

/// The marks in soft ground: footprints, ruts, where a body lay.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct NativeGroundMarksHandle {
    pub value: u64,
}

/// Makes a grid of marks with none in it. Its corner stands at `origin` in
/// the scene, or with a `session` at the world point `anchor` resolved into
/// that session's frame, again after every world-origin rebase.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeGroundMarksCreateRequest {
    pub session: NativeOptionalSpatialSession,
    pub anchor: NativeWorldOriginGlobalPosition,
    pub origin: NativeVec3,
    /// A cell's width in metres, and so the finest a mark can be (0: 0.025).
    /// Halving it takes four times the memory and the work.
    pub cell_size: f32,
    /// Where several grounds lie one over another (a bridge, a cave), how
    /// far up one storey goes in metres. 0: one ground over each place.
    pub level_height: f32,
    /// The most tiles of 64 by 64 cells kept (0: 2048, which is 5,200 square
    /// metres trodden all over and 16 MiB). Past it the marks pressed
    /// longest ago go.
    pub most_tiles: u32,
}

/// A soft ground: a layer that lies over the product's ground. It is drawn
/// `depth` above it, and a mark presses it back down toward it; what stands
/// on the ground stands in the layer.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSoftGround {
    /// The product's number for it, 1 to 7.
    pub id: u32,
    /// Metres it lies over the ground.
    pub depth: f32,
    /// The share of its depth that nothing presses it below, 0 to 1.
    pub firm: f32,
    /// The share of what is pressed out that heaps up beside the mark.
    pub rim: f32,
    /// How steep a mark's side stands, metres up a metre: dry sand 0.7, mud
    /// 1.4, snow 3.
    pub slope: f32,
    /// What pressed ground's colour is multiplied by, linear, and its
    /// roughness where it is pressed as far as it goes.
    pub pressed_color: NativeColor,
    pub pressed_roughness: f32,
    /// Metres over the ground at which water stands in a mark (0: none): a
    /// wet lane's ruts fill.
    pub water: f32,
}

/// Sets soft grounds by their ids; the others stay as they are.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSoftGroundsRequest {
    pub marks: NativeGroundMarksHandle,
    pub grounds: *const NativeSoftGround,
    pub grounds_len: usize,
}

/// What is drawn of a soft ground: a whole material, or one layer of a
/// terrain layer material, which is as deep as it weighs.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeSoftSurface {
    pub material: NativeMaterialHandle,
    /// Which of a terrain layer material's layers, 0 its base; 0 for any
    /// other material.
    pub layer: u32,
    /// The soft ground's id.
    pub ground: u32,
}

/// Every surface that is soft, instead of those before.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSoftSurfacesRequest {
    pub marks: NativeGroundMarksHandle,
    pub surfaces: *const NativeSoftSurface,
    pub surfaces_len: usize,
    /// The soft ground that the snow of `CameraView.SetSnow` is, over
    /// heightfields and voxels, as deep as it covers them (0: none).
    pub snow: u32,
    /// Draws the marks in square steps of the world, this many a metre, for
    /// ground whose textures are crisp pixels: 32 for one of 32 pixels a
    /// metre, or what `CameraView.SetSnow` was given. 0 draws them smooth.
    pub texels_per_metre: f32,
}

/// A sole's or a hoof's underside, for presses to name by `id`: how far each
/// place of a grid over it is above its lowest, metres, x fastest, from its
/// left at the front (−z). A NaN place touches nothing.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeGroundStampRequest {
    pub marks: NativeGroundMarksHandle,
    /// The product's number for it. Setting it again replaces it.
    pub id: u32,
    pub across: u32,
    pub along: u32,
    pub relief: *const f32,
    pub relief_len: usize,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeGroundPressShape {
    #[default]
    Box = 0,
    Ellipsoid = 1,
    /// Its axis is y, its radius the half extents' x.
    Cylinder = 2,
    /// The same with a half ball over each end, past the half height.
    Capsule = 3,
    /// The press's `stamp`, over its half extents' x and z and turned about
    /// the vertical only.
    Stamp = 4,
}

/// Something that presses down: a boot, a hoof, a wheel, a body.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeGroundPress {
    /// The soft ground's id.
    pub ground: u32,
    pub shape: NativeGroundPressShape,
    pub stamp: u32,
    /// The shape's middle over the ground (x and z) and the ground's height
    /// there, in the scene. How high the shape itself is does not matter:
    /// `sink` says how far down it goes.
    pub position: NativeVec3,
    /// With `swept`, where it came from: it pressed all the way.
    pub from: NativeVec3,
    pub swept: bool,
    pub rotation: NativeQuat,
    pub half_extents: NativeVec3,
    /// Up from the ground there (zero: straight up).
    pub normal: NativeVec3,
    /// Metres its lowest part goes below the soft ground's surface.
    pub sink: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeGroundPressesRequest {
    pub marks: NativeGroundMarksHandle,
    pub presses: *const NativeGroundPress,
    pub presses_len: usize,
}

/// What a press did: nothing where the ground was already pressed as far.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeGroundPressed {
    /// Cubic metres of ground it pressed out: what there is to kick up.
    pub volume: f32,
    /// Cells it went into.
    pub cells: u32,
}

/// One for each press, in order; borrowed until the next GroundMarks call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeGroundPressedResult {
    pub pressed: *const NativeGroundPressed,
    pub pressed_len: usize,
}

/// Lays `metres` back into every mark of one soft ground: what snowed, blew
/// or washed in since the last time. Edges soften as it does. A little at a
/// time is as good as all at once.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeGroundFillRequest {
    pub marks: NativeGroundMarksHandle,
    pub ground: u32,
    pub metres: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeGroundMarksSampleRequest {
    pub marks: NativeGroundMarksHandle,
    /// Points on the ground, in the scene.
    pub points: *const NativeVec3,
    pub points_len: usize,
}

/// The mark at a point.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeGroundMark {
    /// Metres it is pressed below the soft ground's surface, however deep
    /// the layer lies there.
    pub pressed: f32,
    /// Metres what was pressed out heaps up over the surface.
    pub rim: f32,
    /// Which soft ground was pressed (0: no mark).
    pub ground: u32,
}

/// One mark for each point in order, or for each cell of an area, x fastest;
/// borrowed until the next GroundMarks call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeGroundMarksSamplesResult {
    pub marks: *const NativeGroundMark,
    pub marks_len: usize,
}

/// Asks for the cells of a rectangle, for something that follows a trail or
/// draws a map of it: `width` by `length` of them, x fastest, the first the
/// one `corner` is in.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeGroundMarksAreaRequest {
    pub marks: NativeGroundMarksHandle,
    pub corner: NativeVec3,
    pub width: u32,
    pub length: u32,
}

/// Puts captured marks in place of those there, into marks of the same cell
/// size and storey height.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeGroundMarksRestoreRequest {
    pub marks: NativeGroundMarksHandle,
    pub captured: NativeByteSlice,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeGroundMarksReadout {
    /// Tiles of 64 by 64 cells with marks in them, and their bytes.
    pub tiles: u32,
    pub bytes: u64,
}

pub type NativeCreateGroundMarks = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeGroundMarksCreateRequest,
    result: *mut NativeGroundMarksHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeDestroyGroundMarks = unsafe extern "C" fn(
    context: *mut c_void,
    marks: NativeGroundMarksHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetSoftGrounds = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeSoftGroundsRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetSoftSurfaces = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeSoftSurfacesRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetGroundStamp = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeGroundStampRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativePressGround = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeGroundPressesRequest,
    result: *mut NativeGroundPressedResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeFillGroundMarks = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeGroundFillRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeClearGroundMarks = unsafe extern "C" fn(
    context: *mut c_void,
    marks: NativeGroundMarksHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSampleGroundMarks = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeGroundMarksSampleRequest,
    result: *mut NativeGroundMarksSamplesResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSampleGroundMarksArea = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeGroundMarksAreaRequest,
    result: *mut NativeGroundMarksSamplesResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeCaptureGroundMarks = unsafe extern "C" fn(
    context: *mut c_void,
    marks: NativeGroundMarksHandle,
    result: *mut NativeByteResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeRestoreGroundMarks = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeGroundMarksRestoreRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeShowGroundMarks = unsafe extern "C" fn(
    context: *mut c_void,
    marks: NativeGroundMarksHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadGroundMarks = unsafe extern "C" fn(
    context: *mut c_void,
    marks: NativeGroundMarksHandle,
    readout: *mut NativeGroundMarksReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

/// Snow, mud, sand and ash that feet, wheels and bodies press into, that hold
/// the mark and fill again. The product says which surfaces are soft, what
/// presses and how far it sinks, and what falls back into the marks; the
/// Engine keeps them, draws them and answers how deep they are.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeGroundMarksApi {
    pub context: *mut c_void,
    pub create: NativeCreateGroundMarks,
    pub destroy: NativeDestroyGroundMarks,
    pub set_grounds: NativeSetSoftGrounds,
    pub set_surfaces: NativeSetSoftSurfaces,
    pub set_stamp: NativeSetGroundStamp,
    pub press: NativePressGround,
    pub fill: NativeFillGroundMarks,
    pub clear: NativeClearGroundMarks,
    /// The marks at points: how deep a foot stands there.
    pub sample: NativeSampleGroundMarks,
    /// The mark of each cell in a rectangle.
    pub sample_area: NativeSampleGroundMarksArea,
    /// Every mark as bytes, for the product's save.
    pub capture: NativeCaptureGroundMarks,
    pub restore: NativeRestoreGroundMarks,
    /// Draws these marks, instead of any others.
    pub show: NativeShowGroundMarks,
    pub hide: NativeShowGroundMarks,
    pub read: NativeReadGroundMarks,
}
