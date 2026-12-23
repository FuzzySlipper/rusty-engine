use std::ffi::c_void;

use crate::*;

/// Water to start from: use its look as it is or change it.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeOceanWater {
    /// Clear, deep, temperate water: blue-green, darker with depth.
    Temperate = 0,
    /// Very clear water over pale sand: turquoise in the shallows.
    Tropical = 1,
    /// Water full of silt off a river or a muddy coast.
    Silty = 2,
}

/// What an ocean's water looks like. Colours are linear, and their alpha is
/// not read.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeOceanLook {
    /// The share of the daylight deep water sends back up, by channel: its
    /// colour from above.
    pub water_color: NativeColor,
    /// How much light each metre of water takes, by channel (per metre). Red
    /// goes first in clear water; silt takes blue too.
    pub absorption: NativeColor,
    /// The light that comes through a crest with the sun behind it, by
    /// channel, as a share of the sun's.
    pub crest_color: NativeColor,
    /// The share of light foam sends back, by channel.
    pub foam_color: NativeColor,
    /// How readily crests break into foam: 0 never, 1 as a real sea does,
    /// more for a whiter one.
    pub foam: f32,
}

/// Draws an ocean in the scene, with this look. A scene shows one ocean:
/// showing another takes its place, and showing it again changes its look.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeOceanShowRequest {
    pub ocean: NativeOceanHandle,
    pub look: NativeOceanLook,
}

pub type NativeOceanPresetLook = unsafe extern "C" fn(
    context: *mut c_void,
    water: NativeOceanWater,
    result: *mut NativeOceanLook,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeShowOcean = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeOceanShowRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

/// Stops drawing an ocean; one that is not shown stays so. Its waves go on
/// for gameplay.
pub type NativeHideOcean = unsafe extern "C" fn(
    context: *mut c_void,
    ocean: NativeOceanHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;
