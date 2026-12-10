//! Generated safe C# declarations for parahuman characters: bodies built
//! from a `parahuman-data/1` bundle (Asset Studio's
//! `studio export-parahuman-data`) and a `parahuman/1` recipe.
//!
//! A product opens a bundle from its content, draws seeded recipes from it or
//! keeps its own, and creates each body as an animated mesh resource fitted
//! to the rest of a clip pack, which the product then associates by joint
//! names and places as any animated mesh.

use std::ffi::c_void;

use crate::{
    NativeByteResult, NativeByteSlice, NativeOperationErrorReceipt, NativeRenderResourceHandle,
    NativeUtf8Slice,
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
}

/// A created body.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterBody {
    /// An animated mesh resource the caller owns.
    pub mesh: NativeRenderResourceHandle,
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

/// The `Characters` service family.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharactersApi {
    pub context: *mut c_void,
    pub open_bundle: NativeOpenCharacterBundle,
    pub close_bundle: NativeCloseCharacterBundle,
    pub generate_recipe: NativeGenerateCharacterRecipe,
    pub create_body: NativeCreateCharacterBody,
}
