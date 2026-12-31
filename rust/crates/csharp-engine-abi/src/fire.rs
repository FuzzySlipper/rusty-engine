use std::ffi::c_void;

use crate::*;

/// Fire in a session: over its voxels, and over open ground the product tells
/// of. One fire burns in as many places at once as it is lit in.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct NativeFireHandle {
    pub value: u64,
}

/// When a fire burns on.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeFireStepping {
    /// By the time that each update admitted, beside what the product does.
    #[default]
    Updates = 0,
    /// By `Step` alone. The same steps with the same calls between them burn
    /// the same way, on any machine and however many an update makes.
    Product = 1,
}

/// Makes a fire that nothing burns in yet. Its cells are the session's voxels.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeFireCreateRequest {
    pub session: NativeSpatialSessionHandle,
    /// Where its chances come from.
    pub seed: u64,
    /// Whether there is ground beside the voxels: the fire then asks for tiles
    /// of it (`ReadWanted`) and waits at their edge until it is given them.
    pub open_ground: bool,
    pub stepping: NativeFireStepping,
}

/// Has a fire whose stepping is `Product` burn on for so many seconds, above 0,
/// with everything done before in the call. No time is dropped.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFireStepRequest {
    pub fire: NativeFireHandle,
    pub seconds: f64,
}

/// What is left where something burnt out.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeFireRemains {
    /// Nothing: what it held up is loose, what it closed off is open.
    #[default]
    Nothing = 0,
    /// Itself, and it burns no more.
    Same = 1,
    /// Voxels of `remains_slot`.
    Slot = 2,
}

/// How voxels, ground or covers of a material slot burn. Areas are of one
/// face, and warmth is over the outside. What is never set does not burn.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeFireMatter {
    pub material_slot: u32,
    /// Kelvin at which it catches: 330 for wood, 180 for spilt oil.
    pub ignites: f32,
    /// Joules that warm a square metre of its skin by a kelvin: how long it
    /// stands a flame. Blades of grass 100, a curtain 600, a beam 2500.
    pub skin: f32,
    /// Watts a square metre loses to the air for each kelvin: 10 off
    /// something solid, 40 off blades and leaves.
    pub sheds: f32,
    /// Watts a square metre gives in full fire: 200,000 for a stack of wood.
    pub power: f32,
    /// Seconds it burns in full fire, and from catching to nearly that.
    pub seconds: f32,
    pub grows: f32,
    /// How well it keeps itself alight. At 1 and more it burns to the end by
    /// itself; much below, only with fire beside it, as logs do.
    pub sustains: f32,
    /// Metres a second it eats its way on without wind or flame: smouldering
    /// thatch 0.001, dry grass 0.02, spilt oil 0.1.
    pub creeps: f32,
    /// Grams of smoke in a megajoule: 5 for grass, 1.5 for dry wood, 20 for
    /// oil.
    pub smoke: f32,
    /// The most water it holds, in kilograms a square metre.
    pub holds: f32,
    /// The slot it becomes half burnt and goes on burning as, if any.
    pub chars: bool,
    pub char_slot: u32,
    pub remains: NativeFireRemains,
    pub remains_slot: u32,
    /// It does not burn: as warm as `ignites` (120 for a window) it cracks, and
    /// falls out in pieces, not all at the same warmth.
    pub breaks: bool,
}

/// Sets matters by their slots, and takes others away: those burn no more.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFireMattersRequest {
    pub fire: NativeFireHandle,
    pub matters: *const NativeFireMatter,
    pub matters_len: usize,
    pub removed: *const u32,
    pub removed_len: usize,
}

/// Weather of a fire's own. Without, it has that of the first of its places
/// that was told any.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeFireWeatherRequest {
    pub fire: NativeFireHandle,
    /// Metres a second, out in the open. In a voxel place the fire has the
    /// draught that is there.
    pub wind: NativeVec3,
    /// Millimetres an hour, on what lies open to the sky.
    pub rain: f32,
}

/// A flame that burns whatever is there: a torch, a brazier, a burner. It
/// lights what it touches until it is moved or taken away.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeFireTorch {
    /// The product's own number for it. Setting it again moves it.
    pub id: u64,
    pub position: NativeVec3,
    /// A torch gives 3,000.
    pub watts: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFireTorchesRequest {
    pub fire: NativeFireHandle,
    pub torches: *const NativeFireTorch,
    pub torches_len: usize,
    pub removed: *const u64,
    pub removed_len: usize,
}

/// Flames that fill a box at once: a fireball, a bottle that breaks.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeFireFlare {
    pub center: NativeVec3,
    pub half_extents: NativeVec3,
    pub joules: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFireFlaresRequest {
    pub fire: NativeFireHandle,
    pub flares: *const NativeFireFlare,
    pub flares_len: usize,
}

/// Water over a box: it puts out the flames there, and what it wets has to dry
/// before it catches.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeFireSplash {
    pub center: NativeVec3,
    pub half_extents: NativeVec3,
    /// Kilograms on each square metre, which is its depth in millimetres.
    pub water: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFireSplashesRequest {
    pub fire: NativeFireHandle,
    pub splashes: *const NativeFireSplash,
    pub splashes_len: usize,
}

/// A cover laid on what is solid in a box and has air over it: spilt oil,
/// straw, a carpet. It burns as its slot's matter does, before what is under
/// it, and the session's voxels know nothing of it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeFireCover {
    pub center: NativeVec3,
    pub half_extents: NativeVec3,
    pub material_slot: u32,
    /// How much of it: at 1 it burns for its matter's seconds (0: 1).
    pub amount: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFireCoversRequest {
    pub fire: NativeFireHandle,
    pub covers: *const NativeFireCover,
    pub covers_len: usize,
}

/// The voxel places its heat and smoke go to, instead of those before: they
/// show in `engine.Smoke`, and their hot smoke sets things alight. The solids
/// set in them (`VoxelPlace.SetSolids`) stop its flames, and burn as their
/// slot's matter does. Fire outside them all burns in the open.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFirePlacesRequest {
    pub fire: NativeFireHandle,
    pub places: *const NativeVoxelPlaceHandle,
    pub places_len: usize,
}

/// Voxel bodies that can burn, beside those the fire has, and those it is to
/// let go of. Their cells are as large as the session's voxels, or smaller:
/// then they burn by blocks about as large as those, which burn the shorter
/// the less there is in them. Bodies detached
/// from the fire's session, and the pieces of those it has, need not be named:
/// they are in it, and go on burning as they were.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFireBodiesRequest {
    pub fire: NativeFireHandle,
    pub bodies: *const NativeVoxelBodyReference,
    pub bodies_len: usize,
    pub removed: *const NativeVoxelBodyReference,
    pub removed_len: usize,
}

/// A tile of open ground: 16 by 16 columns, the first at the voxel
/// (16 `x`, 16 `z`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeFireTile {
    pub x: i32,
    pub z: i32,
}

/// The tiles a fire waits for; borrowed until the next Fire call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFireTilesResult {
    pub tiles: *const NativeFireTile,
    pub tiles_len: usize,
}

/// Ground for a tile, for the first time or again. Each list goes x first,
/// then z.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFireGroundRequest {
    pub fire: NativeFireHandle,
    pub tile: NativeFireTile,
    /// Its 256 heights in the session's frame.
    pub heights: *const f32,
    pub heights_len: usize,
    /// The material slots it is of: one for each column, or one for all.
    pub slots: *const u32,
    pub slots_len: usize,
    /// What grows or lies on it, a slot for each column and
    /// `FireConvenience.Bare` where nothing does; none if it is all bare.
    pub covers: *const u32,
    pub covers_len: usize,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeFireEvent {
    #[default]
    Caught = 0,
    /// It went out with something left to burn.
    Out = 1,
    /// Half of it is gone: it is of `material_slot` now.
    Charred = 2,
    /// It burnt out: what is left is of `material_slot`, if anything is.
    Burnt = 3,
    /// The cover of `material_slot` on it burnt away.
    Bared = 4,
    /// The heat cracked it, and it is gone. It was of `material_slot`.
    Broke = 5,
}

/// Something that happened to a voxel, a column of ground, a cell of a voxel
/// body, or a solid of a place as a whole. The product makes it so in its world
/// (`VoxelUpkeep`, or `FireConvenience.AddEdits` and `BurnBodies`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeFireChange {
    /// The voxel, or the column's top; nothing for a body or a solid.
    pub address: NativeVoxelAddress,
    /// The body whose cell `body_cell` it is, if any.
    pub body: NativeVoxelBodyReference,
    pub body_cell: NativeVoxelBodyCell,
    /// The solid of a place it is, if any: a door, a crate. It caught with the
    /// first of it and is out with the last, it charred once half of it did,
    /// and it burnt out or broke once half of it is gone.
    pub panel: NativeVoxelPlaceSolidReference,
    /// The middle of it now, in the session's frame.
    pub position: NativeVec3,
    /// How many metres wide it is: a voxel, or a cell of a body. What catches
    /// or goes out in a body of small cells is told once for a block of them.
    pub size: f32,
    pub event: NativeFireEvent,
    pub material_slot: u32,
    /// Whether anything stands there after it.
    pub solid: bool,
    /// Whether it is a column of open ground and no voxel.
    pub ground: bool,
}

/// What happened that was not read yet, in order: each change is told of once.
/// Changes to voxels and cells that are gone by now are left out. Borrowed until
/// the next Fire call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFireChangesResult {
    pub changes: *const NativeFireChange,
    pub changes_len: usize,
}

/// A voxel, a column of ground or a cell of a body on fire.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeFireSpot {
    /// The middle of the voxel or cell, or the top of the ground, in the
    /// session's frame.
    pub position: NativeVec3,
    /// The body it is a cell of, if any, or the solid of a place it is part of.
    pub body: NativeVoxelBodyReference,
    pub panel: NativeVoxelPlaceSolidReference,
    pub watts: f32,
    /// Kelvin over the outside, of its skin.
    pub warmth: f32,
    /// What burns.
    pub material_slot: u32,
}

/// Everything on fire; borrowed until the next Fire call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFireSpotsResult {
    pub spots: *const NativeFireSpot,
    pub spots_len: usize,
}

/// Water that dries on something hot, or in flames and hot air.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeFireSteam {
    /// Where the steam comes to the air, in the session's frame.
    pub position: NativeVec3,
    /// Grams a second.
    pub steam: f32,
}

/// Where water dries now; borrowed until the next Fire call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFireSteamsResult {
    pub steams: *const NativeFireSteam,
    pub steams_len: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFireSampleRequest {
    pub fire: NativeFireHandle,
    /// Points in the session's frame.
    pub points: *const NativeVec3,
    pub points_len: usize,
}

/// Fire at a point.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeFireSample {
    /// Whether what is there burns.
    pub burning: bool,
    /// Kelvin over the outside, of the skin of what is there.
    pub warmth: f32,
    /// Watts of flame that go through each square metre there: a torch's tip
    /// 100,000 and more.
    pub flames: f32,
    /// Watts of light that fall on a square metre there from everything on
    /// fire, whatever stands between: 1,000 is a hot day's sun, 2,500 hurts
    /// within a minute, 10,000 at once.
    pub glare: f32,
}

/// One sample per point, in order; borrowed until the next Fire call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFireSamplesResult {
    pub samples: *const NativeFireSample,
    pub samples_len: usize,
}

/// Voxels of the session: from the lowest, so many along each side.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeFireVoxelBox {
    pub corner: NativeVoxelAddress,
    pub size: NativeVoxelBodyCell,
}

/// What of a fire to capture: bodies that burn in it, and boxes of voxels.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFireCaptureRequest {
    pub fire: NativeFireHandle,
    pub bodies: *const NativeVoxelBodyReference,
    pub bodies_len: usize,
    pub boxes: *const NativeFireVoxelBox,
    pub boxes_len: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeFireCaptureReadRequest {
    pub fire: NativeFireHandle,
    /// Waits until the worker has captured it: some milliseconds as a rule, and
    /// as long as it owes work where it is behind.
    pub wait: bool,
}

/// What was captured of one body, or of one box.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeFireCapturedPart {
    /// The body, or none for a box: those come after the bodies, as they were
    /// asked for. A body that was not in the fire is left out.
    pub body: NativeVoxelBodyReference,
    /// Which of the captured bytes are its own.
    pub first: u32,
    pub length: u32,
    /// Of a body all its cells that are there, on fire and charred, in cells as
    /// large as the voxels. Of a box only those that the fire did something to.
    pub cells: u32,
    pub burning: u32,
    pub charred: u32,
    /// Joules those still give until they are burnt out.
    pub fuel: f64,
}

/// What the last asked for is, once it is ready; borrowed until the next Fire
/// call. The changes up to then are among those the fire tells of now.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFireCaptureResult {
    pub ready: bool,
    /// The fire's time then.
    pub time: f64,
    pub parts: *const NativeFireCapturedPart,
    pub parts_len: usize,
    pub bytes: *const u8,
    pub bytes_len: usize,
}

/// Puts back what was captured of a body, into one of the same cells, or of a
/// box of voxels. What stands there now counts: its materials are its own.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFireRestoreRequest {
    pub fire: NativeFireHandle,
    /// A body in the fire, or none for voxels.
    pub body: NativeVoxelBodyReference,
    /// Where the lowest voxel of the box is now.
    pub corner: NativeVoxelAddress,
    pub captured: NativeByteSlice,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeFireRestoreResult {
    /// False for bytes this Engine does not read, of which nothing was put back.
    pub understood: bool,
    /// Cells it had something of, as large as the voxels it was captured in,
    /// and those left out as nothing that burns is there any more.
    pub cells: u32,
    pub left_out: u32,
}

/// A fire as its worker last left it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeFireReadout {
    /// Whether nothing happens, so that no time is spent on it.
    pub at_rest: bool,
    /// Voxels and columns on fire, and all the watts they give.
    pub burning: u32,
    pub watts: f64,
    /// Since it was made: how often something caught, and how often it burnt
    /// out.
    pub caught: u64,
    pub burnt: u64,
    /// Joules that fire and torches have given, and where those went: to the
    /// air, into walls and ground, into the skins of what can burn, and past
    /// the ground known. The rest is in flames.
    pub released: f64,
    pub to_air: f64,
    pub to_solids: f64,
    pub to_skins: f64,
    pub away: f64,
    /// Grams of smoke it has given.
    pub smoke: f64,
    /// Joules that water thrown through flames and hot air took out of them,
    /// and grams of steam that this and what is hot made of water.
    pub to_water: f64,
    pub steam: f64,
    /// Chunks of 16 voxels a side it keeps, and those something happens in.
    pub chunks: u32,
    pub awake: u32,
    /// Simulated seconds run, those waiting, and those dropped because the
    /// worker owed more than a second of work.
    pub time: f64,
    pub pending_seconds: f64,
    pub dropped_seconds: f64,
    /// The worker's time for the last step of a tenth of a second, and its
    /// seconds per simulated second.
    pub step_microseconds: u64,
    pub load: f64,
}

pub type NativeCreateFire = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeFireCreateRequest,
    result: *mut NativeFireHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeDestroyFire = unsafe extern "C" fn(
    context: *mut c_void,
    fire: NativeFireHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetFireMatters = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeFireMattersRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetFireWeather = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeFireWeatherRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetFireTorches = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeFireTorchesRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetFirePlaces = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeFirePlacesRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetFireBodies = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeFireBodiesRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeFlareFire = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeFireFlaresRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeWetFire = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeFireSplashesRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeCoverFire = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeFireCoversRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeStepFire = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeFireStepRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadFireWanted = unsafe extern "C" fn(
    context: *mut c_void,
    fire: NativeFireHandle,
    result: *mut NativeFireTilesResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetFireGround = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeFireGroundRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadFireChanges = unsafe extern "C" fn(
    context: *mut c_void,
    fire: NativeFireHandle,
    result: *mut NativeFireChangesResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadFireBurning = unsafe extern "C" fn(
    context: *mut c_void,
    fire: NativeFireHandle,
    result: *mut NativeFireSpotsResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadFireSteaming = unsafe extern "C" fn(
    context: *mut c_void,
    fire: NativeFireHandle,
    result: *mut NativeFireSteamsResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSampleFire = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeFireSampleRequest,
    result: *mut NativeFireSamplesResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadFire = unsafe extern "C" fn(
    context: *mut c_void,
    fire: NativeFireHandle,
    readout: *mut NativeFireReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeBeginFireCapture = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeFireCaptureRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadFireCapture = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeFireCaptureReadRequest,
    result: *mut NativeFireCaptureResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeRestoreFire = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeFireRestoreRequest,
    result: *mut NativeFireRestoreResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

/// Fire that spreads: flames rise, lean with the wind and lick along what they
/// meet, light crosses gaps, and what gets hot enough catches, burns down,
/// chars and goes out. The product says what burns and lights it, and makes
/// what burnt away so in its world; what fire does to anyone is the product's.
/// It runs on a worker of its own, near fires only, in admitted time or by the
/// product's steps.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeFireApi {
    pub context: *mut c_void,
    pub create: NativeCreateFire,
    pub destroy: NativeDestroyFire,
    pub set_matters: NativeSetFireMatters,
    pub set_weather: NativeSetFireWeather,
    pub set_torches: NativeSetFireTorches,
    pub set_places: NativeSetFirePlaces,
    pub set_bodies: NativeSetFireBodies,
    pub flare: NativeFlareFire,
    pub wet: NativeWetFire,
    pub cover: NativeCoverFire,
    /// The tiles of open ground it waits for.
    pub read_wanted: NativeReadFireWanted,
    pub set_ground: NativeSetFireGround,
    pub read_changes: NativeReadFireChanges,
    pub read_burning: NativeReadFireBurning,
    pub read_steaming: NativeReadFireSteaming,
    /// Fire at points: how hot it is to stand there.
    pub sample: NativeSampleFire,
    pub read: NativeReadFire,
    /// Has the worker write down what each cell is at, for a save or for later:
    /// warmth, fire, water and what is left to burn, not flames in the air,
    /// torches and weather. It changes nothing in the fire. The next one asked
    /// for takes the place of one that is not read yet.
    pub begin_capture: NativeBeginFireCapture,
    pub read_capture: NativeReadFireCapture,
    pub restore: NativeRestoreFire,
    /// The fire burns on beside the call; what is read next waits for it.
    pub step: NativeStepFire,
}
