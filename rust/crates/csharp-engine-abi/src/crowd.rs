use std::ffi::c_void;

use crate::*;

/// Walkers over a session's navigation grids that go round one another.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct NativeCrowdHandle {
    pub value: u64,
}

/// When a crowd is stepped.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeCrowdStepping {
    /// After each update, by the time that update admitted, beside what the
    /// product does then. The next update reads it.
    #[default]
    Updates = 0,
    /// When the product calls `Step`, within that call, and never by itself.
    Product = 1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCrowdCreateRequest {
    pub session: NativeSpatialSessionHandle,
    pub stepping: NativeCrowdStepping,
}

/// Steps a crowd whose stepping is `Product` by so many seconds, above 0. A
/// changed grid is taken over some steps after it was published, however long
/// they are.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCrowdStepRequest {
    pub crowd: NativeCrowdHandle,
    pub seconds: f32,
}

/// Who moves a body.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeCrowdMover {
    /// The crowd. The product reads where it stands.
    #[default]
    Crowd = 0,
    /// The product, by the velocity it reads for it, for a body with a
    /// controller of its own. It says with `Place` where that came to.
    Steered = 1,
    /// The product, as it likes: a player, a cart. The others go round it. It
    /// says with `Place` where it is.
    Product = 2,
}

/// What a body is and how it walks. Setting one that is there changes it where
/// it stands.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCrowdBody {
    /// The product's own number for it.
    pub id: u64,
    /// Where a new body stands: its feet, in the session's frame.
    pub position: NativeVec3,
    /// 0 looks along -Z, a quarter turn along +X.
    pub yaw_radians: f32,
    pub radius: f32,
    /// Metres from front to back, for a cart, a horse or a rowing boat; up to
    /// twice the radius it is round. Its way is found for its radius.
    pub length: f32,
    pub height: f32,
    /// Metres a second when nothing hinders it.
    pub speed: f32,
    /// How much others make way for it, against 1 for most. A child 0.5, a
    /// guard 3, an ox 20.
    pub weight: f32,
    /// Metres it likes to keep from others where there is room.
    pub room: f32,
    /// The part of its radius it takes when it turns sideways in a press: 0.6
    /// for a person, 1 for one with no shoulders to turn, a rat or a wolf,
    /// which keeps its whole width. 0 counts as 0.6.
    pub narrows: f32,
    /// How fast it gains and loses speed, in metres a second each second: 2
    /// for somebody strolling, 20 and more for a creature in a fight, which
    /// then starts and stops within a few steps. 0 counts as 2. Only
    /// for a body that the crowd moves; for a steered one it says no more than
    /// when to brake for a goal it comes to at full speed.
    pub acceleration: f32,
    /// The navigation grid it walks on, 0 for the one published last. Bodies
    /// that may pass other doors walk on other grids, and still go round one
    /// another.
    pub grid_id: u64,
    /// Whether it takes the drops and jumps the grid was derived with. Who does
    /// not goes round by the steps.
    pub leaps: bool,
    pub mover: NativeCrowdMover,
}

/// Sets bodies, and takes others out of the crowd.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCrowdBodiesRequest {
    pub crowd: NativeCrowdHandle,
    pub bodies: *const NativeCrowdBody,
    pub bodies_len: usize,
    pub removed: *const u64,
    pub removed_len: usize,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeCrowdAim {
    /// Stays where it stands, steps aside for who cannot get by, and comes
    /// back.
    #[default]
    Stand = 0,
    /// Goes to `point`, and is there within `distance` metres of it, or where
    /// those who came before it leave room. Where it goes there for another
    /// body, `whom` is that one: it neither goes round that body nor brakes
    /// for it, but doesn't walk into it either. 0, and one that is not there,
    /// is nobody.
    Go = 1,
    /// Keeps a place `distance` metres behind `whom` along the way that one
    /// went, and `right` metres to the right of it.
    Follow = 2,
    /// Goes where `whom`, or `point` where that is 0, has at least `distance`
    /// metres to come.
    Flee = 3,
    /// Goes to whichever of the points of the number `whom` has the shortest
    /// way, by what ways cost now, and is there within `distance` metres of it.
    /// It changes its mind on the way when another becomes the nearest.
    Nearest = 4,
}

/// What a body is after. It stays so until it is set again.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCrowdGoal {
    pub id: u64,
    pub aim: NativeCrowdAim,
    pub point: NativeVec3,
    pub whom: u64,
    pub distance: f32,
    pub right: f32,
    /// Whether one who has gone somewhere turns to `yaw_radians` there.
    pub faces: bool,
    pub yaw_radians: f32,
    /// Whether one that goes to `point` comes there as fast as it walks: it
    /// brakes only as late as its body's `acceleration` allows, and stops
    /// there. Else it slows down over the last metre or so, as people do.
    pub at_full_speed: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCrowdGoalsRequest {
    pub crowd: NativeCrowdHandle,
    pub goals: *const NativeCrowdGoal,
    pub goals_len: usize,
}

/// Where a body the product moves is now. One the crowd moves is put there.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCrowdPlace {
    pub id: u64,
    pub position: NativeVec3,
    pub velocity: NativeVec3,
    pub yaw_radians: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCrowdPlacesRequest {
    pub crowd: NativeCrowdHandle,
    pub places: *const NativeCrowdPlace,
    pub places_len: usize,
}

/// Where somebody looks. Bodies up to `near` metres from the nearest point
/// think every step, those further every second and fourth; beyond `far` they
/// think every eighth and go through one another. All of them stay on the grid
/// and go through no shut door. Without points everybody is near.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCrowdFocusRequest {
    pub crowd: NativeCrowdHandle,
    pub points: *const NativeVec3,
    pub points_len: usize,
    pub near: f32,
    pub far: f32,
}

/// What a crowd keeps away from, instead of what it did before: the smoke and
/// the water of voxel places and the glare of fires. Its workers look at them a
/// few times a second, so the update does not pay for it, and the ways through
/// them cost so many metres more for each metre in them. Everybody then reads
/// what it is like where he is.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCrowdDangersRequest {
    pub crowd: NativeCrowdHandle,
    pub places: *const NativeVoxelPlaceHandle,
    pub places_len: usize,
    pub fires: *const NativeFireHandle,
    pub fires_len: usize,
    /// Metres of detour worth a metre through one gram of smoke in a cubic
    /// metre,
    pub smoke_metres: f32,
    /// through one kilowatt of glare on a square metre, and four times as many
    /// through twice the glare,
    pub glare_metres: f32,
    /// and through water one metre deep.
    pub water_metres: f32,
    /// The depth of water from which a body no longer walks: ways do not lead
    /// through it, and who is in it is `Afloat`. 0 for none.
    pub wades_metres: f32,
}

/// Points that `Nearest` chooses among, instead of those the number had
/// before: ways out, wells, places at a table. Without points it is gone.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCrowdPointsRequest {
    pub crowd: NativeCrowdHandle,
    /// The product's own number for them.
    pub id: u64,
    pub points: *const NativeVec3,
    pub points_len: usize,
}

/// `Dear` and `Closed` navigation areas that a body takes no notice of,
/// instead of those it left out before. Without any, every area of its grid
/// counts. May be changed while the body walks.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCrowdIgnoredAreasRequest {
    pub crowd: NativeCrowdHandle,
    /// The body's number.
    pub id: u64,
    pub areas: *const u64,
    pub areas_len: usize,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeCrowdState {
    /// Where it wants to be: it has arrived, keeps its place, or is safe.
    #[default]
    Stands = 0,
    Walks = 1,
    /// Lets those from the other side of a narrow place come through first.
    Waits = 2,
    /// No way leads there. It stays where it is.
    NoWay = 3,
    /// Drops or jumps, and is in the air. A steered one is to leave the ground
    /// when it first reads this, with `velocity.y`.
    Leaps = 4,
    /// Stands in water deeper than one walks in. The crowd leaves it where it
    /// is, and others go round it: the product lets it swim or sink, saying
    /// with `Place` where that comes to. It keeps its goal, and walks on once
    /// it is out of the deep water.
    Afloat = 5,
}

/// A body as the last step left it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCrowdWalker {
    pub id: u64,
    pub position: NativeVec3,
    /// How it goes, or for a steered one how it wants to go. Upwards only
    /// while it leaps: for a steered one that is, until it lands, the speed
    /// to leave the ground with, and across how to go now.
    pub velocity: NativeVec3,
    pub yaw_radians: f32,
    pub state: NativeCrowdState,
    /// Seconds others have kept it from getting on.
    pub held_seconds: f32,
    /// Metres its way still is.
    pub distance_left: f32,
    /// How far it turns its shoulders to come through a press, 0 to 1. Its
    /// body then takes the part of its radius that `narrows` says. 0 for one
    /// that cannot turn.
    pub sideways: f32,
    /// What it is like where it is, by the dangers the crowd was told of:
    /// grams of smoke in a cubic metre of the air it breathes,
    pub smoke: f32,
    /// watts of a fire's light and heat on a square metre of its chest,
    pub glare: f32,
    /// and metres of water over its feet, in which it goes slower.
    pub water_depth: f32,
}

/// Borrowed until the next call of this service.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCrowdWalkersResult {
    /// All bodies, by their ids.
    pub walkers: *const NativeCrowdWalker,
    pub walkers_len: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCrowdReadout {
    pub bodies: u32,
    pub walking: u32,
    pub waiting: u32,
    pub no_way: u32,
    pub leaping: u32,
    pub afloat: u32,
    /// Those who thought in the last step.
    pub thought: u32,
    /// Ways held, each shared by all who go to one place, and the cells they
    /// grew over in the last step.
    pub ways: u32,
    pub ways_cells: u32,
    /// Narrow places where two sides take turns.
    pub narrow_places: u32,
    /// Whether a changed grid is still being taken in.
    pub grid_pending: bool,
    /// The time the last step took, and what of it the product's calls had to
    /// wait for: all of it where the product steps the crowd.
    pub step_microseconds: u64,
    pub waited_microseconds: u64,
    /// Cells of its grids that dangers make dearer or close, and the workers'
    /// time for the last look at them.
    pub danger_cells: u32,
    pub danger_microseconds: u64,
}

pub type NativeCreateCrowd = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeCrowdCreateRequest,
    result: *mut NativeCrowdHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeDestroyCrowd = unsafe extern "C" fn(
    context: *mut c_void,
    crowd: NativeCrowdHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetCrowdBodies = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeCrowdBodiesRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetCrowdGoals = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeCrowdGoalsRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativePlaceCrowd = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeCrowdPlacesRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetCrowdFocus = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeCrowdFocusRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetCrowdDangers = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeCrowdDangersRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetCrowdPoints = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeCrowdPointsRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetCrowdIgnoredAreas = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeCrowdIgnoredAreasRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeStepCrowd = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeCrowdStepRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadCrowdWalkers = unsafe extern "C" fn(
    context: *mut c_void,
    crowd: NativeCrowdHandle,
    result: *mut NativeCrowdWalkersResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadCrowd = unsafe extern "C" fn(
    context: *mut c_void,
    crowd: NativeCrowdHandle,
    readout: *mut NativeCrowdReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

/// Hundreds of walkers, stepped together: they go round
/// one another and the player, pass narrow places in turn, keep ranks, flee and
/// make way. The product says who is after what and what it means; the crowd
/// says where everybody stands.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCrowdApi {
    pub context: *mut c_void,
    pub create: NativeCreateCrowd,
    pub destroy: NativeDestroyCrowd,
    pub set_bodies: NativeSetCrowdBodies,
    pub set_goals: NativeSetCrowdGoals,
    pub place: NativePlaceCrowd,
    pub set_focus: NativeSetCrowdFocus,
    pub set_dangers: NativeSetCrowdDangers,
    pub set_points: NativeSetCrowdPoints,
    pub set_ignored_areas: NativeSetCrowdIgnoredAreas,
    pub step: NativeStepCrowd,
    pub read_walkers: NativeReadCrowdWalkers,
    pub read: NativeReadCrowd,
}
