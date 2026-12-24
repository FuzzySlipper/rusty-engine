use std::ffi::c_void;

use crate::*;

/// A shot, or anything that throws powder smoke out at once.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativePowderShot {
    /// The muzzle, the pan, the breach.
    pub at: NativeVec3,
    /// The way it is thrown, of any length. None is a charge going off in
    /// the open, which spreads every way.
    pub direction: NativeVec3,
    /// Of powder: a priming pan 0.5, a pistol 5, a musket 9, a
    /// twelve-pounder 1,900.
    pub grams: f32,
    /// How high it is over the ground, on which the smoke lies.
    pub height: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePowderShotsRequest {
    pub shots: *const NativePowderShot,
    pub shots_len: usize,
}

/// How powder smoke hides and lasts. Zeros give what black powder does.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativePowderSmokePolicy {
    /// Square metres the smoke of a gram of powder hides (0: 2.2), for shots
    /// from now on.
    pub hides: f32,
    /// Seconds in which half of it settles (0: 420).
    pub half_life_seconds: f32,
    /// The clouds kept (0: 384): those that have grown into one another are
    /// made one past it.
    pub most_clouds: u32,
}

/// How powder smoke looks. Zeros give what black powder's does.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativePowderSmokeLook {
    /// The share of light it scatters, linear RGB (0: nearly all of it, a
    /// little warm).
    pub albedo: NativeVec3,
    /// How much of that goes on forward, toward 1 (0: 0.55; below 0: none).
    pub forward: f32,
    /// How broken by billows it is, to 1 (0: 0.6; below 0: even haze).
    pub billows: f32,
    /// Leaves it out of the picture. It drifts and hides as before.
    pub hidden: bool,
}

/// A way to look along.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativePowderSmokeLine {
    pub from: NativeVec3,
    pub to: NativeVec3,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePowderSmokeLinesRequest {
    pub lines: *const NativePowderSmokeLine,
    pub lines_len: usize,
}

/// For each line the share of light from one end that gets to the other:
/// a man is made out down to about 0.05, a flash far below that. Nothing
/// solid is looked at. Borrowed until the next PowderSmoke call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePowderSmokeLinesResult {
    pub seen: *const f32,
    pub seen_len: usize,
}

/// A part of the smoke: a Gaussian that drifts and spreads. To a product it
/// is what it keeps in a save; `Restore` takes it back as it was.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativePowderSmokeCloud {
    pub at: NativeVec3,
    /// The square metres it hides in all.
    pub hides: f32,
    /// Its covariance in square metres: xx, yy, zz, then xy, xz, yz.
    pub spread: NativeVec3,
    pub lean: NativeVec3,
    /// The way of its jet, and the rate that is stopped at (0: spent).
    pub direction: NativeVec3,
    pub jet: f32,
    pub age_seconds: f32,
    /// The height of the ground under it.
    pub ground: f32,
    /// Metres per second.
    pub rise: f32,
}

/// All the smoke there is. Borrowed until the next PowderSmoke call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePowderSmokeCloudsResult {
    pub clouds: *const NativePowderSmokeCloud,
    pub clouds_len: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePowderSmokeCloudsRequest {
    pub clouds: *const NativePowderSmokeCloud,
    pub clouds_len: usize,
}

pub type NativeFirePowder = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativePowderShotsRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetPowderSmokePolicy = unsafe extern "C" fn(
    context: *mut c_void,
    policy: *const NativePowderSmokePolicy,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetPowderSmokeLook = unsafe extern "C" fn(
    context: *mut c_void,
    look: *const NativePowderSmokeLook,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadPowderSmokeAlong = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativePowderSmokeLinesRequest,
    result: *mut NativePowderSmokeLinesResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadPowderSmoke = unsafe extern "C" fn(
    context: *mut c_void,
    result: *mut NativePowderSmokeCloudsResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeRestorePowderSmoke = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativePowderSmokeCloudsRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeShiftPowderSmoke = unsafe extern "C" fn(
    context: *mut c_void,
    offset: NativeVec3,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

/// The smoke of black powder in the open air: a shot's jets out and stops,
/// hangs, spreads, leans and drifts in the scene's wind, grows into the
/// smoke of others and settles over minutes. It runs in admitted time, in
/// the cameras' frame, and hides what is behind it the same whoever draws
/// it. The renderer draws it as one lit volume.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePowderSmokeApi {
    pub context: *mut c_void,
    pub fire: NativeFirePowder,
    pub set_policy: NativeSetPowderSmokePolicy,
    pub set_look: NativeSetPowderSmokeLook,
    /// How much is seen through it along lines.
    pub read_along: NativeReadPowderSmokeAlong,
    pub read: NativeReadPowderSmoke,
    /// Puts what `Read` gave in place of all there is; nothing clears it.
    pub restore: NativeRestorePowderSmoke,
    /// Moves all of it, as the product does with what it owns when it moves
    /// the world's origin.
    pub shift: NativeShiftPowderSmoke,
}
