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
    /// Whether a change is waiting to be read.
    pub pending: bool,
    /// Separate bodies of air in its cells, and the openings between them.
    pub pockets: u32,
    pub openings: u32,
    /// The last reading: the cells it read, and its time on the worker.
    pub cells_read: u32,
    pub read_microseconds: u64,
    /// What the reading holds in memory.
    pub bytes: u64,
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

pub type NativeReadVoxelPlace = unsafe extern "C" fn(
    context: *mut c_void,
    place: NativeVoxelPlaceHandle,
    readout: *mut NativeVoxelPlaceReadout,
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
    pub read: NativeReadVoxelPlace,
}
