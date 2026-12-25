use std::ffi::c_void;

use crate::*;

/// What voxels and solids of a material slot do with heat, as a whole: a
/// hollow wall drawn a voxel thick holds little and still passes it through.
/// Slots never set are stone.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeSmokeMaterial {
    pub material_slot: u32,
    /// Watts per metre and kelvin: stone 1.5, wood 0.15, wool 0.04, sheet
    /// metal 45.
    pub conductivity: f32,
    /// Joules per cubic metre and kelvin: stone 2 million, wood 0.8 million,
    /// a hollow wall 0.09 million.
    pub heat_capacity: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSmokeMaterialsRequest {
    pub place: NativeVoxelPlaceHandle,
    pub materials: *const NativeSmokeMaterial,
    pub materials_len: usize,
}

/// A fire, a heater, a leak: something that gives heat and smoke to the air
/// of its box until it is changed or taken away. One buried in solid warms
/// that, and its smoke stays in.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSmokeSource {
    /// The product's own number for it. Setting it again changes it.
    pub id: u64,
    /// Its box in the session's frame; no extents: the voxel it is in.
    pub center: NativeVec3,
    pub half_extents: NativeVec3,
    /// All the heat it gives. Less than nothing cools.
    pub watts: f32,
    /// Grams of smoke a second.
    pub smoke: f32,
    /// The share of its heat, 0 to 1, that leaves it as light: it warms the
    /// solid it shines on, not the air. A third for an open fire.
    pub radiant: f32,
    /// Grams of steam a second: a kettle 0.7, a burst boiler 1000. It brings
    /// no heat but `watts`.
    pub steam: f32,
}

/// Sets sources by their ids and takes others away; the rest stay.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSmokeSourcesRequest {
    pub place: NativeVoxelPlaceHandle,
    pub sources: *const NativeSmokeSource,
    pub sources_len: usize,
    pub removed: *const u64,
    pub removed_len: usize,
}

/// A chimney, a duct or a fan: air goes from one end to the other however
/// solid what is between them is. Warm air rises through it by itself. An end
/// past the place's edge leads outside, and one in solid is shut.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSmokeShaft {
    pub id: u64,
    pub from: NativeVec3,
    pub to: NativeVec3,
    /// Square metres.
    pub area: f32,
    /// Metres a second a fan drives the air at towards `to` (0: no fan).
    pub fan: f32,
}

/// Sets shafts by their ids and takes others away; the rest stay.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSmokeShaftsRequest {
    pub place: NativeVoxelPlaceHandle,
    pub shafts: *const NativeSmokeShaft,
    pub shafts_len: usize,
    pub removed: *const u64,
    pub removed_len: usize,
}

/// Smoke, heat and steam put into the air of a box at once: a grenade, a burst
/// pipe.
/// Less than nothing takes away, and never more smoke than there is.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSmokePuff {
    pub center: NativeVec3,
    pub half_extents: NativeVec3,
    /// Grams.
    pub smoke: f32,
    pub joules: f32,
    /// Grams.
    pub steam: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSmokePuffsRequest {
    pub place: NativeVoxelPlaceHandle,
    pub puffs: *const NativeSmokePuff,
    pub puffs_len: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeSmokePolicyRequest {
    pub place: NativeVoxelPlaceHandle,
    /// Seconds in which half the smoke in the air settles on what it touches
    /// (0: 1200; infinity: none does).
    pub half_life: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSmokeSampleRequest {
    pub place: NativeVoxelPlaceHandle,
    /// Points in the session's frame.
    pub points: *const NativeVec3,
    pub points_len: usize,
}

/// The air at a point, or the solid.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSmokeSample {
    /// Whether the point is in the place, and whether it is in solid.
    pub inside: bool,
    pub solid: bool,
    /// Grams of smoke a cubic metre. In a tenth of a gram a wall is seen 3 m
    /// off and a lamp 9 m, in a hundredth ten times as far.
    pub smoke: f32,
    /// Kelvin over the outside, of the air or of the solid.
    pub warmth: f32,
    /// The draught, in metres a second.
    pub flow: NativeVec3,
    /// Grams of steam a cubic metre that show: a wall is seen 4 m off in one.
    /// What air as warm can take in does not, 4 g outside and 40 at 40 degrees.
    pub steam: f32,
}

/// One sample per point, in order; borrowed until the next Smoke call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSmokeSamplesResult {
    pub samples: *const NativeSmokeSample,
    pub samples_len: usize,
}

/// A box in the session's frame.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSmokeRoomRequest {
    pub place: NativeVoxelPlaceHandle,
    pub min: NativeVec3,
    pub max: NativeVec3,
}

/// The air in a box, solid left out.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSmokeRoom {
    /// Cubic metres.
    pub volume: f32,
    /// Grams of smoke in all of it, and grams a cubic metre where it is
    /// densest.
    pub smoke: f32,
    pub densest: f32,
    /// Kelvin over the outside, on the whole and where it is warmest: below 0
    /// where all of it is colder.
    pub warmth: f32,
    pub warmest: f32,
    /// The draught in metres a second: of all the air taken together, which is
    /// little where it only goes round, and where it is fastest.
    pub flow: NativeVec3,
    pub fastest: f32,
    /// Grams of the steam that shows, in all of it.
    pub steam: f32,
}

/// A line in the session's frame.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSmokeLineRequest {
    pub place: NativeVoxelPlaceHandle,
    pub from: NativeVec3,
    pub to: NativeVec3,
}

/// The smoke and steam on the way from one point to another.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeSmokeLine {
    /// Grams in a square metre of the way.
    pub smoke: f32,
    /// The share of the light from one end that gets to the other. A lamp is
    /// made out down to 0.0003, a thing it shines on down to 0.05. Solid on
    /// the way is not looked at.
    pub seen: f32,
    /// Grams of steam that shows in a square metre of the way.
    pub steam: f32,
}

/// The smoke of one of the place's cells, by the air in it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeSmokeCell {
    /// Cubic metres of air.
    pub air: f32,
    /// Grams a cubic metre of air.
    pub smoke: f32,
    /// Kelvin over the outside.
    pub warmth: f32,
}

/// Every cell of the place, x fastest, then y, then z, as many as its readout
/// says; none before the place was read. Borrowed until the next Smoke call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSmokeCellsResult {
    pub cells: *const NativeSmokeCell,
    pub cells_len: usize,
}

/// Smoke on its way out of the place at one spot: past the edge of its box, up
/// a shaft, or into air outside that is otherwise clear.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSmokeLeaving {
    /// In the session's frame.
    pub at: NativeVec3,
    /// Metres a second it goes through there at. The wind takes it from there.
    pub velocity: NativeVec3,
    /// Grams a second.
    pub smoke: f32,
    /// Kelvin over the place's own air.
    pub warmth: f32,
}

/// Where smoke leaves now; borrowed until the next Smoke call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSmokeLeavingResult {
    pub leaving: *const NativeSmokeLeaving,
    pub leaving_len: usize,
}

/// How a place's smoke looks. Zeros give plain grey smoke, lit by the scene.
/// Its steam is white, whatever the smoke is.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSmokeLook {
    /// Square metres a gram hides (0: 8.7, smoke from flames).
    pub hides: f32,
    /// The colour it scatters, linear RGB (0: 0.6 grey).
    pub albedo: NativeVec3,
    /// Light it gives off per unit of density, linear RGB.
    pub emission: NativeVec3,
    /// The size of its billows in metres (0: 1.5) and how much of it they
    /// take away, 0 to 1 (0: 0.4; below 0: none).
    pub noise_scale: f32,
    pub noise_strength: f32,
    /// Seconds a stirrer's wake takes to settle (0: 3).
    pub settle_seconds: f32,
}

/// Shows a place's smoke in fog region `fog_region`, which the Engine places
/// over the place and fills four times a second while there is smoke to see:
/// an id below 2,147,483,648 that no `CameraView.SetFogRegion` uses, and drawn
/// like those, by the volumetric fog. While there is steam to see that has a
/// region of its own, with 2,147,483,648 more for its id. Its cells are `cell_size` metres (0: the finest that fits
/// one region, from 10 cm), of whole voxels.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSmokeShowRequest {
    pub place: NativeVoxelPlaceHandle,
    pub fog_region: u32,
    pub cell_size: f32,
    pub look: NativeSmokeLook,
}

/// The smoke and heat of a place as its worker last left them.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeSmokeReadout {
    /// Whether nothing happens there, so that no time is spent on it.
    pub at_rest: bool,
    /// Grams in the air now, and since the place was made: given, gone out
    /// past its edge (less what came in), and settled or shut in.
    pub smoke: f64,
    pub smoke_added: f64,
    pub smoke_vented: f64,
    pub smoke_removed: f64,
    /// Joules over the outside in air and solid, and the same of them.
    pub heat: f64,
    pub heat_added: f64,
    pub heat_vented: f64,
    pub heat_removed: f64,
    /// Grams of steam in the air, what does not show too, and the same of it:
    /// it settles within seconds where there is more than the air takes in.
    pub steam: f64,
    pub steam_added: f64,
    pub steam_vented: f64,
    pub steam_removed: f64,
    /// Cells something happens in or beside; the rest take no time.
    pub cells: u32,
    /// Simulated seconds run, those waiting, and those dropped because the
    /// worker owed more than a second of work.
    pub time: f64,
    pub pending_seconds: f64,
    pub dropped_seconds: f64,
    /// The worker's time for the last step of a tenth of a second, and its
    /// seconds per simulated second.
    pub step_microseconds: u64,
    pub load: f64,
    /// The cells of the fog region that shows it (0: not shown), and the
    /// worker's time for its last picture there.
    pub drawn_cells: u32,
    pub draw_microseconds: u64,
}

pub type NativeSetSmokeMaterials = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeSmokeMaterialsRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetSmokePolicy = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeSmokePolicyRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetSmokeSources = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeSmokeSourcesRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetSmokeShafts = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeSmokeShaftsRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativePuffSmoke = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeSmokePuffsRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSampleSmoke = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeSmokeSampleRequest,
    result: *mut NativeSmokeSamplesResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadSmokeRoom = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeSmokeRoomRequest,
    result: *mut NativeSmokeRoom,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadSmokeAlong = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeSmokeLineRequest,
    result: *mut NativeSmokeLine,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadSmokeCells = unsafe extern "C" fn(
    context: *mut c_void,
    place: NativeVoxelPlaceHandle,
    result: *mut NativeSmokeCellsResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadSmokeLeaving = unsafe extern "C" fn(
    context: *mut c_void,
    place: NativeVoxelPlaceHandle,
    result: *mut NativeSmokeLeavingResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeShowSmoke = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeSmokeShowRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeHideSmoke = unsafe extern "C" fn(
    context: *mut c_void,
    place: NativeVoxelPlaceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadSmoke = unsafe extern "C" fn(
    context: *mut c_void,
    place: NativeVoxelPlaceHandle,
    readout: *mut NativeSmokeReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

/// Smoke and heat through a voxel place: they fill rooms from the ceiling
/// down, go out by doors and holes and up shafts, and heat crosses walls. The
/// product says what burns and what its materials do with heat, and reads
/// smoke, warmth and draught; what those do to anyone is the product's. It
/// runs on the place's worker in admitted time, and nowhere at rest.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSmokeApi {
    pub context: *mut c_void,
    pub set_materials: NativeSetSmokeMaterials,
    pub set_policy: NativeSetSmokePolicy,
    pub set_sources: NativeSetSmokeSources,
    pub set_shafts: NativeSetSmokeShafts,
    pub puff: NativePuffSmoke,
    /// The air or the solid at points.
    pub sample: NativeSampleSmoke,
    /// The air of a box: a room.
    pub read_room: NativeReadSmokeRoom,
    /// The smoke between two points, and how much light gets through it.
    pub read_along: NativeReadSmokeAlong,
    pub read_cells: NativeReadSmokeCells,
    /// Where smoke goes out of the place, for the product to show it drift.
    pub read_leaving: NativeReadSmokeLeaving,
    /// Shows the smoke in a fog region the Engine fills, or takes it out of
    /// the picture again.
    pub show: NativeShowSmoke,
    pub hide: NativeHideSmoke,
    pub read: NativeReadSmoke,
}
