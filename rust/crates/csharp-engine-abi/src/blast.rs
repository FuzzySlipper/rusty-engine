use std::ffi::c_void;

use crate::*;

/// The blasts of a voxel place: any number of charges at once.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct NativeBlastHandle {
    pub value: u64,
}

/// Makes ready for charges in a voxel place. It reads the place at once, so
/// that a charge need not wait, and costs nothing until there is one.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeBlastCreateRequest {
    pub place: NativeVoxelPlaceHandle,
    /// The world whose bodies it throws, or none.
    pub world: NativeDynamicsWorldHandle,
    /// How many times as hard as it would it throws them (0: 1). A true blast
    /// moves a full crate less than one is used to from films.
    pub throws: f32,
    /// Metres along the side of the cells its air is solved in; 0 leaves that
    /// to the Engine, which takes half a metre or the nearest the place's
    /// voxels allow. Twice as wide costs an eighth and turns corners as well,
    /// with a softer front.
    pub cell_size: f32,
    /// Its charges make no sound. Otherwise each bangs, from its place and by
    /// its joules, as late and as muffled as the listener is far off.
    pub silent: bool,
    /// The bus it bangs on, and how loud (0: 1).
    pub bus: NativeAudioBus,
    pub volume: f32,
}

/// What voxels, solids and voxel bodies of a material slot do in a blast. What
/// is never set stands whatever comes.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeBlastMatter {
    pub material_slot: u32,
    /// Pascals more on one side than on the other that a wall one voxel thick
    /// stands for long; it stands more for a moment, by its weight. Twice as
    /// thick stands four times that. A solid of the place stands it as it is.
    pub pressure: f32,
    /// Kilograms a cubic metre.
    pub density: f32,
    /// Grams of dust that hang in the air for each kilogram that breaks.
    pub dust: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeBlastMattersRequest {
    pub blast: NativeBlastHandle,
    pub matters: *const NativeBlastMatter,
    pub matters_len: usize,
    pub removed: *const u32,
    pub removed_len: usize,
}

/// Something that goes off.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeBlastCharge {
    /// A point in the air of the place, in the session's frame.
    pub position: NativeVec3,
    /// Joules: 4,200,000 for a kilogram of TNT.
    pub joules: f64,
    /// Grams of smoke it leaves.
    pub smoke: f32,
    /// Joules of flames for the fires of the place (0: none). A tenth of a
    /// second on, once its front has let go of them, they burn for a second in
    /// the gas it left hot, some 12 cubic metres for a kilogram of TNT, and not
    /// behind a wall. 5,000,000 for that kilogram, half of what its gas gives
    /// as it burns, light straw, cloth and oil there, and no beams.
    pub flame: f32,
    /// The product's own number for it (0: none), which its fronts tell.
    pub id: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeBlastChargesRequest {
    pub blast: NativeBlastHandle,
    pub charges: *const NativeBlastCharge,
    pub charges_len: usize,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeBlastBreakKind {
    /// A voxel of the session: `address`.
    #[default]
    Voxel = 0,
    /// A solid set into the place, as a whole: `id` is the product's.
    Solid = 1,
    /// A piece of a voxel body that stood there, a voxel of the place wide:
    /// `id` is the body's.
    Body = 2,
}

/// Something that gave way. The product makes it so in its world
/// (`BlastConvenience.AddEdits`), or leaves it standing.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeBlastBreak {
    pub kind: NativeBlastBreakKind,
    pub material_slot: u32,
    pub address: NativeVoxelAddress,
    pub id: u64,
    /// The middle of what broke in the session's frame, and how wide it is
    /// (0 for a solid).
    pub position: NativeVec3,
    pub size: f32,
    /// How it leaves, in metres a second.
    pub velocity: NativeVec3,
}

/// What broke since this was last asked, in order; borrowed until the next
/// Blast call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeBlastBreaksResult {
    pub breaks: *const NativeBlastBreak,
    pub breaks_len: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeBlastSampleRequest {
    pub blast: NativeBlastHandle,
    /// Points in the session's frame.
    pub points: *const NativeVec3,
    pub points_len: usize,
}

/// What the front of a charge did at a point.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeBlastFront {
    /// The charge's `id`. Fronts that come as one are of the one with the most
    /// joules.
    pub charge: u64,
    /// Seconds since it came.
    pub since: f32,
    /// Which way it ran, a metre long: from the charge, or from the door it
    /// came through.
    pub direction: NativeVec3,
    /// The highest pressure since, Pa, as a cell of air had it, and all of it
    /// added up, Pa·s: over the outside's, or over what an earlier charge had
    /// left there.
    pub peak: f32,
    pub impulse: f32,
    /// The fastest the air went since, m/s.
    pub gust: f32,
}

/// What a blast did at a point.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeBlastSample {
    /// Whether there is air of the place there.
    pub open: bool,
    /// How many fronts came by, one for each charge: echoes are none. The last
    /// of them, and the one before it as it was when that came.
    pub fronts: u32,
    pub front: NativeBlastFront,
    pub before: NativeBlastFront,
    /// The pressure over the outside's and the air's speed, now.
    pub pressure: f32,
    pub wind: NativeVec3,
    /// The pushes there from all fronts so far: N·s on each cubic metre of a
    /// thing, by the pressure round it, and on each square metre it shows the
    /// wind (`BlastExposure` keeps count).
    pub heave: NativeVec3,
    pub drag: NativeVec3,
    /// Goes up as the place comes to rest and those pushes and fronts are
    /// forgotten.
    pub round: u32,
}

/// One sample per point, in order; borrowed until the next Blast call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeBlastSamplesResult {
    pub samples: *const NativeBlastSample,
    pub samples_len: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeBlastHearRequest {
    pub blast: NativeBlastHandle,
    pub charge: NativeBlastCharge,
    /// Ears, in the session's frame.
    pub points: *const NativeVec3,
    pub points_len: usize,
}

/// How a charge is heard at a point.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeBlastHeard {
    /// From 1 for a kilogram of TNT close by to 0 out of earshot: what a player
    /// there hears, before the bus.
    pub loudness: f32,
    /// Seconds from the charge until it is heard, by the way it comes.
    pub seconds: f32,
    /// The point it is heard from: the charge, or the corner it comes round.
    pub arrives_from: NativeVec3,
}

/// One for each point, in order; borrowed until the next Blast call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeBlastHeardResult {
    pub heard: *const NativeBlastHeard,
    pub heard_len: usize,
}

/// The blasts of a place as their worker last left them.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeBlastReadout {
    /// Whether nothing stirs and no room is under pressure, so that no time is
    /// spent on it.
    pub at_rest: bool,
    /// Whether the place was read and a charge starts at once.
    pub ready: bool,
    /// Charges that went off, and those that were in solid, outside, or in a
    /// room full of water.
    pub charges: u64,
    pub duds: u64,
    /// Since it was made: voxels, solids and pieces of bodies that broke.
    pub broken: u64,
    /// Cells of air that stir, and that a front came to.
    pub awake: u32,
    pub cells: u32,
    pub cell_size: f32,
    /// Joules that charges put in, and that left the place or came to rest.
    pub joules: f64,
    pub joules_left: f64,
    /// Simulated seconds run, those waiting, and those dropped because the
    /// worker owed more than a second of work.
    pub time: f64,
    pub pending_seconds: f64,
    pub dropped_seconds: f64,
    /// The worker's time for all of it since the place last was at rest, and
    /// its bytes.
    pub work_microseconds: u64,
    pub bytes: u64,
}

pub type NativeCreateBlast = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeBlastCreateRequest,
    result: *mut NativeBlastHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeDestroyBlast = unsafe extern "C" fn(
    context: *mut c_void,
    blast: NativeBlastHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetBlastMatters = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeBlastMattersRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeDetonateBlast = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeBlastChargesRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadBlastBreaks = unsafe extern "C" fn(
    context: *mut c_void,
    blast: NativeBlastHandle,
    result: *mut NativeBlastBreaksResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSampleBlast = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeBlastSampleRequest,
    result: *mut NativeBlastSamplesResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeHearBlast = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeBlastHearRequest,
    result: *mut NativeBlastHeardResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadBlast = unsafe extern "C" fn(
    context: *mut c_void,
    blast: NativeBlastHandle,
    readout: *mut NativeBlastReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

/// Blasts in a voxel place: a front runs through its rooms, comes back from
/// walls, turns corners and goes through doors, stays pent up in a shut room,
/// breaks what is weaker than it is and lets itself out. It throws the bodies
/// of a Dynamics world and drives the place's smoke, fires and water. The
/// product says what goes off, how hard, and what its materials stand; what a
/// blast does to anyone is the product's. It runs on a worker of its own in
/// admitted time.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeBlastApi {
    pub context: *mut c_void,
    pub create: NativeCreateBlast,
    pub destroy: NativeDestroyBlast,
    pub set_matters: NativeSetBlastMatters,
    pub detonate: NativeDetonateBlast,
    pub read_breaks: NativeReadBlastBreaks,
    pub sample: NativeSampleBlast,
    /// How a charge is heard by others than the player, whether or not it goes
    /// off: through walls, round corners and by the way there.
    pub hear: NativeHearBlast,
    pub read: NativeReadBlast,
}
