//! The player's own choices: what the game declares, what the Engine offers
//! wherever a game uses the part it belongs to, and what the player chose.
//! The Engine keeps the choices for the install and answers the options menu;
//! the product declares and reads.
use crate::{
    NativeControllerButton, NativeKeyboardControl, NativeOperationErrorReceipt,
    NativePointerButton, NativeUtf8Slice,
};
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
    /// Looking round with the mouse: its speed and direction.
    MouseLook = 4,
    /// Looking round with a controller's stick: its speed and direction, and
    /// which stick does it.
    StickLook = 5,
    /// How far a stick moves before it counts, in hundredths; `start` is the
    /// game's own.
    StickDeadZone = 6,
    /// How wide the view is, in degrees; `start` is the game's own.
    FieldOfView = 7,
    /// How much the view moves of itself: head bob, shakes and sway.
    CameraMotion = 8,
    /// How large the interface is.
    InterfaceSize = 9,
    /// How large the text is, for a game whose screens follow the page's
    /// `--rusty-text-scale`.
    TextSize = 10,
    /// Text and lines that stand out more, for a game whose screens follow
    /// the page's `data-rusty-contrast`.
    StrongerContrast = 11,
}

/// The game uses `part` as long as the set lives.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlayerOptionPartRequest {
    pub set: NativePlayerOptionSetHandle,
    pub part: NativePlayerOptionPart,
    /// The game's own value, for the parts that say so.
    pub start: f64,
}

/// The player's choices about looking, as of the start of the current
/// product call, over the game's own.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativePlayerLookReadout {
    /// Times the game's own speed.
    pub mouse_speed: f32,
    /// Up and down the other way round from the game's own.
    pub mouse_inverted: bool,
    pub stick_speed: f32,
    pub stick_inverted: bool,
    /// The left stick looks and the right one moves.
    pub sticks_swapped: bool,
    /// Of the stick's reach, from 0 to 1; below 0 while the game's own holds.
    pub stick_dead_zone: f32,
    /// 0 while the game's own holds.
    pub field_of_view_degrees: f32,
    /// 1 is all of the game's own, 0 none.
    pub camera_motion: f32,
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
    /// Why the picture is not drawn as asked, or that it will be after a
    /// restart; mostly empty.
    pub note: NativeUtf8Slice,
    pub chosen: bool,
}

/// Borrowed until the next call of this service.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlayerOptionEntriesResult {
    pub entries: *const NativePlayerOptionEntry,
    pub entries_len: usize,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeWheelDirection {
    None = 0,
    Up = 1,
    Down = 2,
}

/// A key, a mouse button, one notch of the wheel or a controller button: at
/// most one of the four, or none.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeActionControl {
    pub keyboard: NativeKeyboardControl,
    pub pointer_button: NativePointerButton,
    pub wheel: NativeWheelDirection,
    pub controller_button: NativeControllerButton,
}

/// Whether the player may choose between holding an action's key and
/// pressing it once for on and once for off.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePlayerActionSwitching {
    /// It works the game's one way.
    None = 0,
    /// The player may choose; it is held until they do.
    Hold = 1,
    /// The player may choose; it is switched until they do.
    Switch = 2,
}

/// Something the player does with a key, which joins its set after those
/// before it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlayerActionRequest {
    pub set: NativePlayerOptionSetHandle,
    /// What its keys are kept under. Renaming it forgets them.
    pub name: NativeUtf8Slice,
    pub label: NativeUtf8Slice,
    /// The heading it is under; may be empty.
    pub group: NativeUtf8Slice,
    /// The sets it is live in, one on each line; empty where it always is.
    pub sets: NativeUtf8Slice,
    /// The action whose controls it has until the player gives it its own;
    /// may be empty.
    pub follows: NativeUtf8Slice,
    /// Why the player cannot change its controls; empty where they can.
    pub fixed_because: NativeUtf8Slice,
    pub switching: NativePlayerActionSwitching,
    /// Of keyboard and mouse.
    pub first: NativeActionControl,
    pub second: NativeActionControl,
    pub button: NativeControllerButton,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlayerActionsReadRequest {
    pub set: NativePlayerOptionSetHandle,
}

/// One control of an action, the action by the order in which its set
/// declared it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlayerBinding {
    pub action: u32,
    pub control: NativeActionControl,
    /// What a player calls the control.
    pub label: NativeUtf8Slice,
}

/// Borrowed until the next call of this service.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlayerBindingsResult {
    pub bindings: *const NativePlayerBinding,
    pub bindings_len: usize,
}

/// One action as the menu shows it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlayerActionEntry {
    pub name: NativeUtf8Slice,
    pub label: NativeUtf8Slice,
    pub group: NativeUtf8Slice,
    /// The sets it is live in, one on each line; empty for one that always is.
    pub sets: NativeUtf8Slice,
    /// The names of its controls, one on each line.
    pub controls: NativeUtf8Slice,
    /// What a player calls each of them, one on each line.
    pub control_labels: NativeUtf8Slice,
    /// Why the player cannot change them; empty where they can.
    pub fixed_because: NativeUtf8Slice,
    pub switching: NativePlayerActionSwitching,
    /// The player changed something about it.
    pub chosen: bool,
}

/// Borrowed until the next call of this service.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlayerActionEntriesResult {
    pub entries: *const NativePlayerActionEntry,
    pub entries_len: usize,
}

/// What to do about a control that another action has.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePlayerBindingClash {
    /// Refuse, and say who has it.
    Refuse = 0,
    /// The others lose it.
    Take = 1,
    /// The others get what this action had; refused where one of them cannot.
    Swap = 2,
}

/// Gives an action a control by their names, as the menu does.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlayerBindRequest {
    pub action: NativeUtf8Slice,
    pub control: NativeUtf8Slice,
    /// 0 or 1 for a key or mouse button; 0 for a controller button.
    pub slot: u32,
    pub clash: NativePlayerBindingClash,
}

/// Takes a control from an action.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlayerUnbindRequest {
    pub action: NativeUtf8Slice,
    pub control: NativeUtf8Slice,
}

/// Has an action held or switched.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlayerActionSwitchRequest {
    pub action: NativeUtf8Slice,
    pub switched: bool,
}

/// Puts an action's controls back to the game's own; every action's with an
/// empty name.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlayerActionForgetRequest {
    pub action: NativeUtf8Slice,
    /// Puts the actions that have one of its controls by now back too, rather
    /// than refuse.
    pub others: bool,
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
pub type NativeReadPlayerLook = unsafe extern "C" fn(
    *mut c_void,
    *mut NativePlayerLookReadout,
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

pub type NativeDeclarePlayerAction = unsafe extern "C" fn(
    *mut c_void,
    *const NativePlayerActionRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadPlayerBindings = unsafe extern "C" fn(
    *mut c_void,
    *const NativePlayerActionsReadRequest,
    *mut NativePlayerBindingsResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadPlayerActionEntries = unsafe extern "C" fn(
    *mut c_void,
    *mut NativePlayerActionEntriesResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeBindPlayerAction = unsafe extern "C" fn(
    *mut c_void,
    *const NativePlayerBindRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeUnbindPlayerAction = unsafe extern "C" fn(
    *mut c_void,
    *const NativePlayerUnbindRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeSwitchPlayerAction = unsafe extern "C" fn(
    *mut c_void,
    *const NativePlayerActionSwitchRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeForgetPlayerAction = unsafe extern "C" fn(
    *mut c_void,
    *const NativePlayerActionForgetRequest,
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
    pub read_look: NativeReadPlayerLook,
    pub read_entries: NativeReadPlayerOptionEntries,
    /// Refused with `ENGINE_PLAYER_OPTION_CHANGE` and why, as the menu is.
    pub change: NativeChangePlayerOption,
    pub forget: NativeForgetPlayerOption,
    pub declare_action: NativeDeclarePlayerAction,
    /// The controls of a set's actions, as the player has them.
    pub read_bindings: NativeReadPlayerBindings,
    pub read_actions: NativeReadPlayerActionEntries,
    /// These four are refused with `ENGINE_PLAYER_OPTION_CHANGE` and why, as
    /// the menu is.
    pub bind: NativeBindPlayerAction,
    pub unbind: NativeUnbindPlayerAction,
    pub switch_action: NativeSwitchPlayerAction,
    pub forget_action: NativeForgetPlayerAction,
}
