use std::ffi::c_void;

use crate::*;

/// Water that keeps coming into the air of a box, or going out of it, until it
/// is changed or taken away: a spring, a burst main, a pump, a drain.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativePlaceWaterSource {
    /// The product's own number for it. Setting it again changes it.
    pub id: u64,
    /// Its box in the session's frame; no extents: the voxel it is in.
    pub center: NativeVec3,
    pub half_extents: NativeVec3,
    /// Cubic metres a second. Less than nothing takes what stands higher than
    /// the foot of the box.
    pub rate: f32,
}

/// Sets sources by their ids and takes others away; the rest stay.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlaceWaterSourcesRequest {
    pub place: NativeVoxelPlaceHandle,
    pub sources: *const NativePlaceWaterSource,
    pub sources_len: usize,
    pub removed: *const u64,
    pub removed_len: usize,
}

/// A water field, or none (a zero handle; `default` in C#).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeOptionalWaterField {
    pub field: NativeWaterFieldHandle,
}

/// An ocean, or none (a zero handle; `default` in C#).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeOptionalOcean {
    pub ocean: NativeOceanHandle,
}

/// What stands past the place's edge where its openings there lie in a box.
/// Everywhere else is lower ground, where what flows out is gone.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativePlaceWaterOutside {
    pub id: u64,
    /// The box in the session's frame, about the openings it is for.
    pub center: NativeVec3,
    pub half_extents: NativeVec3,
    /// How high still water stands there, in the session's frame. Not read
    /// where a field or an ocean is named.
    pub level: f32,
    /// A water field the place runs out into and is flooded from: each takes
    /// what the other gives. None unless named.
    pub field: NativeOptionalWaterField,
    /// An ocean whose waves come in. None unless named.
    pub ocean: NativeOptionalOcean,
    /// Whether a canal, a river or a sewer goes on there as it is in the place:
    /// waves run out along it, and it sinks at the edge while the place draws
    /// from it. Otherwise they come back from there as from a lake's open water.
    /// Not read where a field or an ocean is named.
    pub goes_on: bool,
}

/// Sets outsides by their ids and takes others away; the rest stay.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlaceWaterOutsidesRequest {
    pub place: NativeVoxelPlaceHandle,
    pub outsides: *const NativePlaceWaterOutside,
    pub outsides_len: usize,
    pub removed: *const u64,
    pub removed_len: usize,
}

/// A box in the session's frame.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativePlaceWaterBox {
    pub center: NativeVec3,
    pub half_extents: NativeVec3,
}

/// Fills the air of boxes with water that has long stood there: a tank, a
/// flooded cellar. It stands as high as the box, and nothing stirs. Boxes that
/// make up one tank go in one request.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlaceWaterFillRequest {
    pub place: NativeVoxelPlaceHandle,
    pub boxes: *const NativePlaceWaterBox,
    pub boxes_len: usize,
}

/// Water put into the air of a box at once: a bucket. Less than nothing takes
/// it out, and never more than there is.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativePlaceWaterPour {
    pub center: NativeVec3,
    pub half_extents: NativeVec3,
    /// Cubic metres.
    pub volume: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlaceWaterPourRequest {
    pub place: NativeVoxelPlaceHandle,
    pub pours: *const NativePlaceWaterPour,
    pub pours_len: usize,
}

/// Draws a place's water, or with no material stops drawing it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlaceWaterPresentRequest {
    pub place: NativeVoxelPlaceHandle,
    /// The surface's look: a water material.
    pub material: NativeOptionalMaterial,
    /// The look of what falls: rougher, with faster ripples. The surface's
    /// unless named.
    pub falls_material: NativeOptionalMaterial,
    /// Material slots of voxels and solids that can be seen through: water
    /// behind them shows its side.
    pub clear_slots: *const u32,
    pub clear_slots_len: usize,
    /// The look of that side: drawn from its front alone, or it is seen from
    /// within the water too. The surface's unless named.
    pub side_material: NativeOptionalMaterial,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlaceWaterSampleRequest {
    pub place: NativeVoxelPlaceHandle,
    /// Points in the session's frame.
    pub points: *const NativeVec3,
    pub points_len: usize,
}

/// The water at a point.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativePlaceWaterSample {
    /// Whether the point is in the place, whose water is then all there is: no
    /// ocean and no water field.
    pub inside: bool,
    pub solid: bool,
    /// Whether it is under water, as it is drawn.
    pub wet: bool,
    /// Whether water stands here, over the point or under it in the same cell.
    pub stands: bool,
    /// Its surface's height in the session's frame, and the way that faces.
    pub surface: f32,
    pub normal: NativeVec3,
    /// How deep the point is, in metres.
    pub depth: f32,
    /// The depth that would press as the water does here: more, in a flooded
    /// tunnel under a lake.
    pub pressure: f32,
    /// The share, 0 to 1, of the air here that is water falling through.
    pub falling: f32,
    /// Metres a second.
    pub velocity: NativeVec3,
}

/// One sample per point, in order; borrowed until the next PlaceWater call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlaceWaterSamplesResult {
    pub samples: *const NativePlaceWaterSample,
    pub samples_len: usize,
}

/// A box in the session's frame.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativePlaceWaterRoomRequest {
    pub place: NativeVoxelPlaceHandle,
    pub min: NativeVec3,
    pub max: NativeVec3,
}

/// The water of a room, cell by cell: a cell counts where its middle is in
/// the box.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativePlaceWaterRoom {
    /// Cubic metres.
    pub volume: f32,
    /// Whether any stands there.
    pub stands: bool,
    /// The highest it does, in the session's frame.
    pub surface: f32,
}

/// Water that falls or shoots through the air, from the opening it leaves to
/// what it strikes: where a product hears it and throws up spray.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativePlaceWaterStream {
    /// In the session's frame.
    pub from: NativeVec3,
    pub to: NativeVec3,
    /// Cubic metres a second.
    pub flow: f32,
    /// How fast it strikes, in metres a second.
    pub speed: f32,
    /// Whether it strikes something, and does not leave past the edge.
    pub strikes: bool,
}

/// The streams of a place. Borrowed until the next PlaceWater call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlaceWaterStreamsResult {
    pub streams: *const NativePlaceWaterStream,
    pub streams_len: usize,
}

/// The water of one body of air in a cell, to bring it back by.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativePlaceWaterSaved {
    /// The cell, and a voxel of it the water stands in.
    pub cell: u32,
    pub voxel: u32,
    /// Cubic metres.
    pub volume: f64,
}

/// All the water in a place. Borrowed until the next PlaceWater call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlaceWaterSavedResult {
    pub saved: *const NativePlaceWaterSaved,
    pub saved_len: usize,
}

/// Puts saved water into a place of the same box and cells. What was flowing
/// starts again from rest, and what finds its cell full of solid is lost.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlaceWaterRestoreRequest {
    pub place: NativeVoxelPlaceHandle,
    pub saved: *const NativePlaceWaterSaved,
    pub saved_len: usize,
}

/// Says what materials stand against the water of a place, by slot, as they do
/// against a blast (`NativeBlastMatter.pressure`; the rest is not looked at),
/// and that others stand whatever presses on them, as they do until they are
/// named here. A wall gives way where the water on one side of it presses so
/// much more than what is on the other: a metre of it presses with 9,810
/// pascals at its foot. A pane or a wall of boards bears that over a metre of
/// its height, and a solid of the place over all of it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlaceWaterMattersRequest {
    pub place: NativeVoxelPlaceHandle,
    pub matters: *const NativeBlastMatter,
    pub matters_len: usize,
    pub removed: *const u32,
    pub removed_len: usize,
}

/// The water of a place as its worker last left it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativePlaceWaterReadout {
    /// Whether nothing moves there, so that no time is spent on it.
    pub at_rest: bool,
    /// Cubic metres there now: what was given less what was taken, left and
    /// lost since the place was made.
    pub volume: f64,
    /// Put in by sources, fills, pours and restores.
    pub given: f64,
    /// Drained by sources and poured out by the product.
    pub taken: f64,
    /// Gone out past the edge, less what came in there.
    pub left: f64,
    /// Shut into solid with nowhere to go.
    pub lost: f64,
    /// Voxels and solids that gave way under it since the place was made.
    pub broken: u64,
    /// Bodies of air whose water moves; the rest take no time.
    pub moving: u32,
    /// Those that `ReadStreams` gives.
    pub streams: u32,
    /// Simulated seconds run.
    pub time: f64,
    /// Those waiting for the worker.
    pub pending_seconds: f64,
    /// Those dropped because it owed more than a second of work.
    pub dropped_seconds: f64,
    /// The worker's time for the last step.
    pub step_microseconds: u64,
    /// Its seconds of work for a simulated one.
    pub load: f64,
    /// Its time for the last surface and what calls read.
    pub surface_microseconds: u64,
    pub triangles: u32,
}

pub type NativeSetPlaceWaterSources = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativePlaceWaterSourcesRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetPlaceWaterOutsides = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativePlaceWaterOutsidesRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeFillPlaceWater = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativePlaceWaterFillRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativePourPlaceWater = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativePlaceWaterPourRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetPlaceWaterMatters = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativePlaceWaterMattersRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadPlaceWaterBreaks = unsafe extern "C" fn(
    context: *mut c_void,
    place: NativeVoxelPlaceHandle,
    result: *mut NativeBlastBreaksResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativePresentPlaceWater = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativePlaceWaterPresentRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSamplePlaceWater = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativePlaceWaterSampleRequest,
    result: *mut NativePlaceWaterSamplesResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadPlaceWaterRoom = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativePlaceWaterRoomRequest,
    result: *mut NativePlaceWaterRoom,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadPlaceWaterStreams = unsafe extern "C" fn(
    context: *mut c_void,
    place: NativeVoxelPlaceHandle,
    result: *mut NativePlaceWaterStreamsResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSavePlaceWater = unsafe extern "C" fn(
    context: *mut c_void,
    place: NativeVoxelPlaceHandle,
    result: *mut NativePlaceWaterSavedResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeRestorePlaceWater = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativePlaceWaterRestoreRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadPlaceWater = unsafe extern "C" fn(
    context: *mut c_void,
    place: NativeVoxelPlaceHandle,
    readout: *mut NativePlaceWaterReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

/// Water inside a voxel place, where it stacks, falls and goes through holes:
/// tanks, flooded cellars, sumps, sewers. The product says what feeds it, what
/// drains it and what stands outside; the Engine moves it by the place's rooms
/// and openings and keeps every litre. It runs on the place's worker in
/// admitted time, and nowhere at rest. Rivers, lakes and floods over open
/// ground are WaterField's, and the sea is Ocean's.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlaceWaterApi {
    pub context: *mut c_void,
    pub set_sources: NativeSetPlaceWaterSources,
    pub set_outsides: NativeSetPlaceWaterOutsides,
    pub fill: NativeFillPlaceWater,
    pub pour: NativePourPlaceWater,
    pub set_matters: NativeSetPlaceWaterMatters,
    /// What gave way under the water since this was last asked. It stands there
    /// until the product takes it away, and the water goes through once it has.
    pub read_breaks: NativeReadPlaceWaterBreaks,
    pub present: NativePresentPlaceWater,
    /// The water at points: a swimmer's head, a camera.
    pub sample: NativeSamplePlaceWater,
    pub read_room: NativeReadPlaceWaterRoom,
    pub read_streams: NativeReadPlaceWaterStreams,
    /// All the water there, once the worker has done what it was given.
    pub save: NativeSavePlaceWater,
    pub restore: NativeRestorePlaceWater,
    pub read: NativeReadPlaceWater,
}
