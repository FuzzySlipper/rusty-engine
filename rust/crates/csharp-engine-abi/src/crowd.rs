use std::ffi::c_void;

use crate::*;

/// Walkers over a session's navigation grids that go round one another.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct NativeCrowdHandle {
    pub value: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCrowdCreateRequest {
    pub session: NativeSpatialSessionHandle,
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
    /// those who came before it leave room.
    Go = 1,
    /// Keeps a place `distance` metres behind `whom` along the way that one
    /// went, and `right` metres to the right of it.
    Follow = 2,
    /// Goes where `whom`, or `point` where that is 0, has at least `distance`
    /// metres to come.
    Flee = 3,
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
    /// body then takes six tenths of its radius.
    pub sideways: f32,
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
    /// The worker's time for the last step, and what of it the update after
    /// had to wait for.
    pub step_microseconds: u64,
    pub waited_microseconds: u64,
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

/// Hundreds of walkers, stepped together between two updates: they go round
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
    pub read_walkers: NativeReadCrowdWalkers,
    pub read: NativeReadCrowd,
}
