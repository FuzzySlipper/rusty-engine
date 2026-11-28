//! Generated safe C# declarations for Catchlight `.clm` puppets, a trial
//! feature (#11213): the Engine draws each puppet appearance into a texture
//! it shows as a sprite, whenever the appearance's pose changes.
//!
//! A product creates a puppet resource from a `.clm` container's bytes,
//! makes appearances that show it and publishes them as objects, plays one
//! embedded clip per appearance through a playback, and sets named params.

use std::ffi::c_void;

use crate::{
    NativeAppearanceHandle, NativeBillboardMode, NativeByteSlice, NativeColor,
    NativeOperationErrorReceipt, NativeSpriteDepthPolicy, NativeSpriteSizeMode, NativeUtf8Slice,
    NativeVec2, NativeVec4,
};

/// A `.clm` puppet the Engine read.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativePuppetResourceHandle {
    pub value: u64,
}

/// One appearance's playback of the puppet's embedded clips.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativePuppetPlaybackHandle {
    pub value: u64,
}

/// A `.clm` container's bytes, as product content (a bundle entry) holds
/// them; copied before the call returns.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePuppetResourceCreateRequest {
    pub clm: NativeByteSlice,
}

/// A name the puppet carries, borrowed by its result.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePuppetName {
    pub name: NativeUtf8Slice,
}

/// A created puppet and the rectangle it draws in.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePuppetResourceInfo {
    pub resource: NativePuppetResourceHandle,
    /// `x0, y0, width, height` in puppet units, y up: what every frame of
    /// every clip draws, and what an appearance frames.
    pub bounds: NativeVec4,
}

/// Names a puppet carries, borrowed until the next Puppets call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePuppetNameResult {
    pub names: *const NativePuppetName,
    pub names_len: usize,
}

/// An appearance that shows a puppet as a sprite. The Engine draws the
/// puppet's bounds, widened to the texture's aspect, into a texture of
/// `texture_width` by `texture_height` texels, straight alpha.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePuppetAppearanceRequest {
    pub puppet: NativePuppetResourceHandle,
    /// The point, in puppet units, that sits at the object's origin: its
    /// ground anchor. (0, 0) is the puppet's own origin.
    pub pivot: NativeVec2,
    /// Metres (CSS pixels for a `Pixel`-sized one) per puppet unit. A
    /// negative x mirrors the puppet.
    pub scale: NativeVec2,
    pub billboard: NativeBillboardMode,
    pub size_mode: NativeSpriteSizeMode,
    pub depth: NativeSpriteDepthPolicy,
    /// Linear RGBA multiplying the puppet.
    pub tint: NativeColor,
    pub texture_width: u32,
    pub texture_height: u32,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePuppetPlaybackLoopMode {
    Loop = 0,
    /// Plays to the clip's last frame and holds it.
    Once = 1,
}

/// Plays `clip` on the appearance from its first frame at `speed` times
/// its rate, as the product advances it each update. An appearance has at
/// most one playback.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePuppetPlaybackCreateRequest {
    pub appearance: NativeAppearanceHandle,
    pub clip: NativeUtf8Slice,
    pub loop_mode: NativePuppetPlaybackLoopMode,
    pub speed: f32,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePuppetPlaybackControl {
    /// Plays `clip` from its first frame, looped or once, at `speed`.
    Play = 0,
    Pause = 1,
    Resume = 2,
    /// Stops the clip and returns the puppet to its rest pose.
    Stop = 3,
}

/// `clip`, `loop_mode` and `speed` are read by `Play` only.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePuppetPlaybackControlRequest {
    pub playback: NativePuppetPlaybackHandle,
    pub control: NativePuppetPlaybackControl,
    pub clip: NativeUtf8Slice,
    pub loop_mode: NativePuppetPlaybackLoopMode,
    pub speed: f32,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativePuppetPlaybackState {
    #[default]
    Stopped = 0,
    Playing = 1,
    Paused = 2,
    /// A `Once` clip reached its last frame and holds it.
    Completed = 3,
}

/// Advances the playback through the exact Rust-admitted facts bound to the
/// active Product.Update callback, as `AdvanceSpritePlayback` does: their
/// fixed step times their admitted step count, times the playback's speed.
/// The product cannot supply or replace those facts; replaying the
/// operation in one admitted update is a no-op.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePuppetPlaybackAdvanceRequest {
    pub playback: NativePuppetPlaybackHandle,
}

/// A playback as its latest advance left it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativePuppetPlaybackReadout {
    pub state: NativePuppetPlaybackState,
    /// Seconds into the clip, after speed; a looping clip's time grows past
    /// its length.
    pub time: f64,
}

/// Sets the named param of the appearance's puppet; a playing clip that
/// keys the param plays over it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePuppetParameterRequest {
    pub appearance: NativeAppearanceHandle,
    pub name: NativeUtf8Slice,
    pub value: f32,
}

pub type NativeCreatePuppetResource = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativePuppetResourceCreateRequest,
    result: *mut NativePuppetResourceInfo,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeDestroyPuppetResource = unsafe extern "C" fn(
    context: *mut c_void,
    resource: NativePuppetResourceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

/// The puppet's embedded `catchlight.animations` clips, or its params in
/// the model's order.
pub type NativeReadPuppetNames = unsafe extern "C" fn(
    context: *mut c_void,
    resource: NativePuppetResourceHandle,
    result: *mut NativePuppetNameResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeCreatePuppetAppearance = unsafe extern "C" fn(
    context: *mut c_void,
    request: NativePuppetAppearanceRequest,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeCreatePuppetPlayback = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativePuppetPlaybackCreateRequest,
    result: *mut NativePuppetPlaybackHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeDestroyPuppetPlayback = unsafe extern "C" fn(
    context: *mut c_void,
    playback: NativePuppetPlaybackHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeControlPuppetPlayback = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativePuppetPlaybackControlRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeAdvancePuppetPlayback = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativePuppetPlaybackAdvanceRequest,
    readout: *mut NativePuppetPlaybackReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadPuppetPlayback = unsafe extern "C" fn(
    context: *mut c_void,
    playback: NativePuppetPlaybackHandle,
    readout: *mut NativePuppetPlaybackReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetPuppetParameter = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativePuppetParameterRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

/// Catchlight `.clm` puppets drawn by the Engine as sprites: a trial
/// feature.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePuppetsApi {
    pub context: *mut c_void,
    pub create_puppet_resource: NativeCreatePuppetResource,
    pub destroy_puppet_resource: NativeDestroyPuppetResource,
    pub read_puppet_clips: NativeReadPuppetNames,
    pub read_puppet_parameters: NativeReadPuppetNames,
    pub create_puppet_appearance: NativeCreatePuppetAppearance,
    pub destroy_appearance: crate::NativeDestroyAppearance,
    pub create_puppet_playback: NativeCreatePuppetPlayback,
    pub destroy_puppet_playback: NativeDestroyPuppetPlayback,
    pub control_puppet_playback: NativeControlPuppetPlayback,
    pub advance_puppet_playback: NativeAdvancePuppetPlayback,
    pub read_puppet_playback: NativeReadPuppetPlayback,
    pub set_puppet_parameter: NativeSetPuppetParameter,
}
