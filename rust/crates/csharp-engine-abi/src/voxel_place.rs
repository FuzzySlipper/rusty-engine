use std::ffi::c_void;

use crate::*;

/// A place in a session's voxels: a building, a cave, a level. The Engine
/// keeps its rooms and the openings between them, which is what smoke, heat
/// and water go by.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct NativeVoxelPlaceHandle {
    pub value: u64,
}

/// Names the box of `size` voxels from `min` in a session as one place. Its
/// cells, which smoke and water count in, are `cell` fine voxels a side, and
/// `subdivide` fine voxels go along one of the session's. The box grows
/// upwards along each axis to whole cells. Past its edge is the open air.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelPlaceCreateRequest {
    pub session: NativeSpatialSessionHandle,
    pub min: NativeVoxelAddress,
    pub size_x: u32,
    pub size_y: u32,
    pub size_z: u32,
    /// Fine voxels along a cell's side, 4 to 16 (0: as many as make a cell
    /// nearest to a metre).
    pub cell: u32,
    /// Fine voxels along a session voxel's side (0: 1). Voxels of half a
    /// metre and more are too coarse for a door or a thin wall set into the
    /// place: 4 or 8 reads them finely enough.
    pub subdivide: u32,
    /// Material slots that let things through as if they were air: grass, a
    /// grating.
    pub open_slots: *const u32,
    pub open_slots_len: usize,
}

/// A turned box of solid that is not in the session's voxels: a door, a
/// shutter, a crate, a wall built of meshes. It shuts what it stands in
/// however thin it is. Its middle, rotation and half extents are in the
/// session's frame.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeVoxelPlaceSolid {
    /// The product's own number for it. Setting it again moves it.
    pub id: u64,
    pub center: NativeVec3,
    pub rotation: NativeQuat,
    pub half_extents: NativeVec3,
    pub material_slot: u32,
}

/// Names a solid of a voxel place, for what tells of one.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelPlaceSolidReference {
    /// The place's handle, and 0 where no solid is meant.
    pub place: u64,
    pub id: u64,
}

/// Sets solids by their ids and takes others away; the rest stay.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelPlaceSolidsRequest {
    pub place: NativeVoxelPlaceHandle,
    pub solids: *const NativeVoxelPlaceSolid,
    pub solids_len: usize,
    pub removed: *const u64,
    pub removed_len: usize,
}

/// What it is like outside a place. Air under the open sky is outside too, in
/// the place's box and past it: a yard or a street, but not a porch, a passage
/// or a hole in a roof under 2.5 m wide.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeVoxelPlaceWeatherRequest {
    pub place: NativeVoxelPlaceHandle,
    /// Metres a second, level; what of it points up or down is not looked at.
    /// It presses on every door, window and shaft from the outside by the way
    /// that faces, and carries off smoke that is outside.
    pub wind: NativeVec3,
    /// Kelvin the place's air is warmer than outside while nothing happens in
    /// it, as a heated house's on a cold night: 0 where it is as warm. It draws
    /// in below and out above. What `Smoke` calls warmth is over the place's
    /// own.
    pub warmth: f32,
    /// Millimetres an hour. It falls into the place's water where something
    /// open to the sky at least half a metre deep holds it: a room under a hole
    /// in its roof, a yard, a crater.
    pub rain: f32,
}

/// A place as the Engine last read it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeVoxelPlaceReadout {
    /// The box it covers, in the session's voxels.
    pub min: NativeVoxelAddress,
    pub size_x: u32,
    pub size_y: u32,
    pub size_z: u32,
    /// Metres along a cell's side, and cells along each axis.
    pub cell_size: f32,
    pub cells_x: u32,
    pub cells_y: u32,
    pub cells_z: u32,
    /// Times its voxels were read; 0 until the first reading is there.
    pub reads: u64,
    /// Whether a change is waiting to be read, or for smoke or water to go by
    /// it.
    pub pending: bool,
    /// Separate bodies of air in its cells, and the openings between them.
    pub pockets: u32,
    pub openings: u32,
    /// The last reading: the cells that are not as they were by it, and its time
    /// on the worker.
    pub cells_read: u32,
    pub read_microseconds: u64,
    /// Seconds of the worker that readings took for a simulated one, over the
    /// last one. What smoke and water take to go by them is in their loads.
    pub load: f64,
    /// What the reading holds in memory.
    pub bytes: u64,
}

/// Asks what a shock reaches from a point through all that is connected: water
/// that stands in the place, and what is made of the slots that conduct,
/// solid voxels and open ones alike, solids and voxel bodies too. Lengths are
/// metres, points in the session's frame.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelPlaceShockRequest {
    pub place: NativeVoxelPlaceHandle,
    /// Where it strikes. If nothing that conducts touches this it goes nowhere.
    pub from: NativeVec3,
    /// How far it goes, along its way.
    pub reach: f32,
    /// Material slots that conduct: iron, a grating.
    pub conducting_slots: *const u32,
    pub conducting_slots_len: usize,
    /// How deep water must stand to carry it (0: a centimetre).
    pub water_depth: f32,
    /// How near a point must be to what conducts to touch it (0: 10 cm).
    pub touch: f32,
    /// Points to answer for, such as someone's feet.
    pub points: *const NativeVec3,
    pub points_len: usize,
}

/// Whether a shock reaches a point, and how far it goes to there.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeVoxelPlaceShockPoint {
    pub reached: bool,
    pub distance: f32,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeVoxelPlaceShockedKind {
    /// Something of a slot that conducts, dry.
    #[default]
    Dry = 0,
    /// The surface of water.
    Surface = 1,
    /// Water with more of it above.
    UnderWater = 2,
}

/// Something a shock reaches, a cell across at most: what is larger comes in
/// several.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeVoxelPlaceShocked {
    /// About its middle, and on the water if that is what there is to see.
    pub at: NativeVec3,
    pub distance: f32,
    pub kind: NativeVoxelPlaceShockedKind,
}

/// What a shock reaches, borrowed until the next call on this service.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelPlaceShockResult {
    /// From near to far.
    pub shocked: *const NativeVoxelPlaceShocked,
    pub shocked_len: usize,
    /// One for each point of the request, in order.
    pub points: *const NativeVoxelPlaceShockPoint,
    pub points_len: usize,
}

pub type NativeCreateVoxelPlace = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeVoxelPlaceCreateRequest,
    result: *mut NativeVoxelPlaceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeDestroyVoxelPlace = unsafe extern "C" fn(
    context: *mut c_void,
    place: NativeVoxelPlaceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetVoxelPlaceSolids = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeVoxelPlaceSolidsRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetVoxelPlaceWeather = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeVoxelPlaceWeatherRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadVoxelPlace = unsafe extern "C" fn(
    context: *mut c_void,
    place: NativeVoxelPlaceHandle,
    readout: *mut NativeVoxelPlaceReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeTraceVoxelPlaceShock = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeVoxelPlaceShockRequest,
    result: *mut NativeVoxelPlaceShockResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

/// Places in a session's voxels whose rooms and openings the Engine keeps, on
/// a worker, reading again only what an edit or a door changed. Smoke, heat
/// and water run in a place; the product names it once for all of them.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelPlaceApi {
    pub context: *mut c_void,
    pub create: NativeCreateVoxelPlace,
    pub destroy: NativeDestroyVoxelPlace,
    pub set_solids: NativeSetVoxelPlaceSolids,
    /// The wind, the cold and the rain outside, for its smoke and its water.
    pub set_weather: NativeSetVoxelPlaceWeather,
    pub read: NativeReadVoxelPlace,
    pub trace_shock: NativeTraceVoxelPlaceShock,
}
