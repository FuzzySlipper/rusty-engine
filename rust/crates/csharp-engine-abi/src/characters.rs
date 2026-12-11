//! Generated safe C# declarations for parahuman characters: bodies built
//! from a `parahuman-data/1` bundle (Asset Studio's
//! `studio export-parahuman-data`) and a `parahuman/1` recipe.
//!
//! A product opens a bundle from its content, draws seeded recipes from it or
//! keeps its own, and creates each body as an animated mesh resource fitted
//! to the rest of a clip pack, which the product then associates by joint
//! names and places as any animated mesh.
//!
//! A `Medium` body carries the bundle's eight facial expressions as morph
//! targets. A portrait lets the Engine play them on an animation instance
//! of the body: it blinks on its own and moves its mouth to a speech level,
//! over a mood and base expression the product sets.

use std::ffi::c_void;

use crate::{
    NativeAnimationInstanceHandle, NativeByteResult, NativeByteSlice, NativeOperationErrorReceipt,
    NativeRenderResourceHandle, NativeUtf8Slice,
};

/// A bundle the Engine read from product content.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeCharacterBundleHandle {
    pub value: u64,
}

/// A bundle's `manifest.json` in product content; its other files are read
/// from beside it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterBundleRequest {
    pub path: NativeUtf8Slice,
}

/// The kind of person a seeded recipe draws.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeNpcArchetype {
    #[default]
    Townsfolk = 0,
    Guard = 1,
    Adventurer = 2,
    Noble = 3,
}

/// A seeded recipe's body: drawn from the seed, or chosen.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeCharacterGender {
    #[default]
    Seeded = 0,
    Female = 1,
    Male = 2,
}

/// A seeded `parahuman/1` recipe from a bundle's catalogs. The same seed,
/// archetype and gender draw the same recipe from the same bundle.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterRecipeRequest {
    pub bundle: NativeCharacterBundleHandle,
    pub seed: u64,
    pub archetype: NativeNpcArchetype,
    pub gender: NativeCharacterGender,
}

/// A body's mesh detail.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeCharacterLod {
    /// About 3,100 triangles: crowds and distant characters.
    #[default]
    Low = 0,
    /// About 26,800 triangles: foreground and portrait characters.
    Medium = 1,
}

/// A body built from a recipe, fitted to the rest of `rest_from`'s rig: its
/// bones turned the way the rig's bones point at rest and its joints resting
/// in the rig's frames, so the pack's clips play on it once associated by
/// joint names.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterBodyRequest {
    pub bundle: NativeCharacterBundleHandle,
    /// A `parahuman/1` recipe (UTF-8 JSON), borrowed for the call.
    pub recipe: NativeByteSlice,
    pub lod: NativeCharacterLod,
    /// An admitted animation clip pack naming the 22 Mixamo body joints.
    pub rest_from: NativeRenderResourceHandle,
    /// The side of the composited skin and face texture in texels; 0 draws
    /// the body in its skin tone without one.
    pub skin_texture_size: u32,
    /// Sampled nearest texel, for pixel art.
    pub nearest: bool,
    /// Built on an Engine worker, off the update: the call returns the
    /// body's mesh at once, not yet `ready`, and the build joins the call's
    /// preparation batch (`NativeResourcePreparationReadout`), which
    /// completes once the body draws. A body the bundle kept is ready at
    /// once.
    pub deferred: bool,
}

/// A created body.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterBody {
    /// An animated mesh resource the caller owns.
    pub mesh: NativeRenderResourceHandle,
    /// Built: its mesh can be used. Until then every use of the mesh but
    /// reading the body and releasing it is refused with
    /// `CSHARP_CHARACTERS_BODY_PREPARING`, and its height and hips scale are
    /// 0.
    pub ready: bool,
    /// Height from the soles to the top of the head, in metres.
    pub height: f32,
    /// The body's `mixamorig:Hips` rest height over the clip pack's: the
    /// scale `Animation.FitAnimationClipTranslation` fits the pack's hips
    /// travel to this body by.
    pub hips_scale: f32,
    /// Equal for bodies built from equal recipes.
    pub recipe_key: u64,
}

pub type NativeOpenCharacterBundle = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCharacterBundleRequest,
    *mut NativeCharacterBundleHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeCloseCharacterBundle = unsafe extern "C" fn(
    *mut c_void,
    NativeCharacterBundleHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeGenerateCharacterRecipe = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCharacterRecipeRequest,
    *mut NativeByteResult,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeCreateCharacterBody = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCharacterBodyRequest,
    *mut NativeCharacterBody,
    *mut NativeOperationErrorReceipt,
) -> i32;
/// A body by its mesh: whether it is built yet. A body whose build failed
/// is refused with the failure, until its mesh is released.
pub type NativeReadCharacterBody = unsafe extern "C" fn(
    *mut c_void,
    NativeRenderResourceHandle,
    *mut NativeCharacterBody,
    *mut NativeOperationErrorReceipt,
) -> i32;

/// A portrait's mood: a base expression it holds while it blinks and
/// talks.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeCharacterMood {
    #[default]
    Neutral = 0,
    Happy = 1,
    Stern = 2,
    Surprised = 3,
    Angry = 4,
    Wink = 5,
}

/// The weight of each of a body's facial expressions, from 0 to 1: its
/// morph targets `blink_L`, `blink_R`, `mouth_open`, `mouth_oh`,
/// `mouth_smile`, `mouth_frown`, `brow_up` and `brow_furrow`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeCharacterExpression {
    pub blink_left: f32,
    pub blink_right: f32,
    pub mouth_open: f32,
    pub mouth_oh: f32,
    pub mouth_smile: f32,
    pub mouth_frown: f32,
    pub brow_up: f32,
    pub brow_furrow: f32,
}

/// A portrait the Engine plays on an animation instance of a `Medium`
/// body, on unscaled host time (it keeps moving while gameplay time is
/// held): its mood's expression with `expression`
/// added (each weight up to 1), blinks when `auto_blink`, and its mouth
/// moving with `speech_level` (0 silent to 1 loud, as from a voice's level
/// or a typewriter). Setting it again changes these and keeps its blink
/// timing; its weights replace the instance's own for those eight targets.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterPortraitRequest {
    pub instance: NativeAnimationInstanceHandle,
    pub mood: NativeCharacterMood,
    pub expression: NativeCharacterExpression,
    pub speech_level: f32,
    pub auto_blink: bool,
}

pub type NativeSetCharacterPortrait = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCharacterPortraitRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
/// Stops an instance's portrait; its expressions return to its own morph
/// weights.
pub type NativeClearCharacterPortrait = unsafe extern "C" fn(
    *mut c_void,
    NativeAnimationInstanceHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;

/// The `Characters` service family.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharactersApi {
    pub context: *mut c_void,
    pub open_bundle: NativeOpenCharacterBundle,
    pub close_bundle: NativeCloseCharacterBundle,
    pub generate_recipe: NativeGenerateCharacterRecipe,
    pub create_body: NativeCreateCharacterBody,
    pub read_body: NativeReadCharacterBody,
    pub set_portrait: NativeSetCharacterPortrait,
    pub clear_portrait: NativeClearCharacterPortrait,
}
