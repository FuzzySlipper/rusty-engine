//! The player's own choices: what the game declares, what the Engine offers
//! wherever a game uses the part it belongs to, and what the player chose.
//! The Engine keeps the choices for the install and answers the options menu;
//! the product declares and reads.
use crate::{NativeOperationErrorReceipt, NativeUtf8Slice};
use std::ffi::c_void;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativePlayerOptionSetHandle {
    pub value: u64,
}

/// Explicit empty request, as the generated direct API takes one input.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativePlayerOptionSetRequest {
    pub reserved: u32,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePlayerOptionKind {
    /// A number between two others.
    Range = 0,
    /// On or off: 1 or 0.
    Toggle = 1,
    /// One of a few, by its place in the list.
    Choice = 2,
}

/// One option of the game's own, which joins its set after those before it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlayerOptionRequest {
    pub set: NativePlayerOptionSetHandle,
    pub kind: NativePlayerOptionKind,
    /// What the choice is kept under. Renaming it forgets the choice.
    pub name: NativeUtf8Slice,
    pub label: NativeUtf8Slice,
    /// What the menu says about it; may be empty.
    pub description: NativeUtf8Slice,
    /// The tab it is on; empty for the game's own.
    pub tab: NativeUtf8Slice,
    /// The heading it is under; may be empty.
    pub group: NativeUtf8Slice,
    /// What a range counts in; may be empty.
    pub unit: NativeUtf8Slice,
    pub minimum: f64,
    pub maximum: f64,
    pub step: f64,
    /// The value until the player chooses: a number, 0 or 1, or the place of
    /// a choice.
    pub start: f64,
}

/// One more choice of the set's latest option.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlayerOptionChoiceRequest {
    pub set: NativePlayerOptionSetHandle,
    /// What the choice is kept as.
    pub name: NativeUtf8Slice,
    pub label: NativeUtf8Slice,
}

/// A part of the Engine with options of its own, which the menu shows where
/// a game uses the part. The Engine notices sounds by itself, and remembers
/// them for the next start.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePlayerOptionPart {
    /// Sounds on the effects bus.
    Effects = 0,
    /// Sounds on the ambient bus.
    Ambience = 1,
    /// Sounds on the interface bus.
    InterfaceSounds = 2,
    /// Sounds on the music bus.
    Music = 3,
}

/// The game uses `part` as long as the set lives.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlayerOptionPartRequest {
    pub set: NativePlayerOptionSetHandle,
    pub part: NativePlayerOptionPart,
}

/// An option of a set by the order in which it was declared.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlayerOptionReadRequest {
    pub set: NativePlayerOptionSetHandle,
    pub option: u32,
}

/// The value as of the start of the current product call, or as this call
/// changed it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlayerOptionReadout {
    pub value: f64,
    /// The player chose it; false while it is what the game starts with.
    pub chosen: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlayerOptionsReadout {
    /// Grows with every change of any choice.
    pub revision: u64,
}

/// Changes one option by its name, the game's or the Engine's, as the menu
/// does: a number, `on` or `off`, or a choice's name.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlayerOptionChangeRequest {
    pub name: NativeUtf8Slice,
    pub value: NativeUtf8Slice,
}

/// Puts one option back to what the game starts with; every option with an
/// empty name.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlayerOptionForgetRequest {
    pub name: NativeUtf8Slice,
}

/// One option as the menu shows it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlayerOptionEntry {
    pub kind: NativePlayerOptionKind,
    pub name: NativeUtf8Slice,
    pub label: NativeUtf8Slice,
    pub description: NativeUtf8Slice,
    pub tab: NativeUtf8Slice,
    pub group: NativeUtf8Slice,
    pub unit: NativeUtf8Slice,
    pub minimum: f64,
    pub maximum: f64,
    pub step: f64,
    /// The value and the one it starts with, as a change names them.
    pub value: NativeUtf8Slice,
    pub start: NativeUtf8Slice,
    /// The names of its choices, one on each line.
    pub choices: NativeUtf8Slice,
    pub chosen: bool,
}

/// Borrowed until the next call of this service.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlayerOptionEntriesResult {
    pub entries: *const NativePlayerOptionEntry,
    pub entries_len: usize,
}

pub type NativeCreatePlayerOptionSet = unsafe extern "C" fn(
    *mut c_void,
    *const NativePlayerOptionSetRequest,
    *mut NativePlayerOptionSetHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyPlayerOptionSet = unsafe extern "C" fn(
    *mut c_void,
    NativePlayerOptionSetHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeDeclarePlayerOption = unsafe extern "C" fn(
    *mut c_void,
    *const NativePlayerOptionRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeDeclarePlayerOptionChoice = unsafe extern "C" fn(
    *mut c_void,
    *const NativePlayerOptionChoiceRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeUsePlayerOptionPart = unsafe extern "C" fn(
    *mut c_void,
    *const NativePlayerOptionPartRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadPlayerOption = unsafe extern "C" fn(
    *mut c_void,
    *const NativePlayerOptionReadRequest,
    *mut NativePlayerOptionReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadPlayerOptions = unsafe extern "C" fn(
    *mut c_void,
    *mut NativePlayerOptionsReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadPlayerOptionEntries = unsafe extern "C" fn(
    *mut c_void,
    *mut NativePlayerOptionEntriesResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeChangePlayerOption = unsafe extern "C" fn(
    *mut c_void,
    *const NativePlayerOptionChangeRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeForgetPlayerOption = unsafe extern "C" fn(
    *mut c_void,
    *const NativePlayerOptionForgetRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlayerOptionsApi {
    pub context: *mut c_void,
    /// Opens a set of options the game declares together and lets go of
    /// together.
    pub create_set: NativeCreatePlayerOptionSet,
    /// Its options leave the menu; what the player chose is kept.
    pub destroy_set: NativeDestroyPlayerOptionSet,
    /// Refused with `ENGINE_PLAYER_OPTION_NAME` when the Engine has an
    /// option of that name.
    pub declare: NativeDeclarePlayerOption,
    pub declare_choice: NativeDeclarePlayerOptionChoice,
    pub use_part: NativeUsePlayerOptionPart,
    pub read_option: NativeReadPlayerOption,
    pub read: NativeReadPlayerOptions,
    pub read_entries: NativeReadPlayerOptionEntries,
    /// Refused with `ENGINE_PLAYER_OPTION_CHANGE` and why, as the menu is.
    pub change: NativeChangePlayerOption,
    pub forget: NativeForgetPlayerOption,
}
