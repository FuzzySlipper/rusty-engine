//! Generated safe C# declarations for parahuman characters: bodies built
//! from a `parahuman-data/1` bundle (Asset Studio's
//! `studio export-parahuman-data`) and a `parahuman/1` recipe.
//!
//! A product opens a bundle from its content, draws seeded recipes from it or
//! keeps its own, and creates each body as an animated mesh resource fitted
//! to the rest of a clip pack, which the product then associates by joint
//! names and places as any animated mesh.
//!
//! A body draws its eyes and the recipe's garments. A `Medium` body carries
//! the bundle's eight facial expressions as morph targets. A portrait lets
//! the Engine play them on an animation instance of the body: it blinks on
//! its own, moves its mouth to a speech level and darts its eyes, over a
//! mood and base expression the product sets. A gaze turns the eyes.
//!
//! A garment the product opts into a soft slot is left out of the body and
//! handed to the product as a surface for `SoftBodies`.

use std::ffi::c_void;

use crate::{
    NativeAnimationInstanceHandle, NativeByteResult, NativeByteSlice, NativeContentReferenceHandle,
    NativeDestroyMaterial, NativeDynamicsSoftBodyJointAttachment, NativeMaterialHandle,
    NativeOperationErrorReceipt, NativeRenderResourceHandle, NativeUtf8Slice, NativeVec2,
    NativeVec3,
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

/// A bundle's `manifest.json` retained from product content, a build content
/// bundle, or an opened `.rpak` container (`ProductContentBundle.OpenReference`);
/// its other files are read relative to it from that same content source.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterBundleFromContentRequest {
    pub manifest: NativeContentReferenceHandle,
}

/// A `parahuman-overlay/1` pack's `manifest.json` in product content, layered
/// onto an open bundle that has built no body yet; its other files are read
/// from beside it. Its wardrobe pieces, garment textures and face layers add
/// to the bundle's or replace those with the same id, and a later overlay
/// wins over an earlier one.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterBundleOverlayRequest {
    pub bundle: NativeCharacterBundleHandle,
    pub path: NativeUtf8Slice,
}

/// A `parahuman-overlay/1` pack's `manifest.json` retained from product content,
/// a build content bundle, or an opened `.rpak` container, layered onto an open
/// bundle that has built no body yet; its other files are read relative to it
/// from that same content source (which may differ from the base bundle's
/// source).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterBundleOverlayFromContentRequest {
    pub bundle: NativeCharacterBundleHandle,
    pub manifest: NativeContentReferenceHandle,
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
    /// Samples the skin and iris nearest texel, for pixel art. A recipe
    /// whose face layers sample nearest (an `amiga-pixel` recipe) does so
    /// without it.
    pub nearest: bool,
    /// Built on an Engine worker, off the update: the call returns the
    /// body's mesh at once, not yet `ready`, and the build joins the call's
    /// preparation batch (`NativeResourcePreparationReadout`), which
    /// completes once the body draws. A body the bundle kept is ready at
    /// once.
    pub deferred: bool,
    /// Garment slots, separated by commas (such as `cloak`), whose
    /// soft-capable garment the body leaves out, to be read with
    /// `ReadSoftGarment` and simulated by `SoftBodies`. Empty bakes every
    /// garment into the body. A listed slot whose garment is not
    /// soft-capable stays baked, with a warning.
    pub soft_slots: NativeUtf8Slice,
    /// Garment slots, separated by commas (such as `skirt,cloak`), whose
    /// soft-capable garment stays in the body and may be moved as cloth by
    /// the renderer where its garment solving is on
    /// (`RendererSettings`): one character's at a time, the one nearest the
    /// camera, and two garments of it, the inmost. Elsewhere it follows the
    /// skeleton as it would without.
    pub solved_slots: NativeUtf8Slice,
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
    /// How many garments it left out for `SoftBodies` (`ReadSoftGarment`);
    /// 0 until it is ready.
    pub soft_garments: u32,
}

pub type NativeOpenCharacterBundle = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCharacterBundleRequest,
    *mut NativeCharacterBundleHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeOpenCharacterBundleFromContent = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCharacterBundleFromContentRequest,
    *mut NativeCharacterBundleHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeExtendCharacterBundle = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCharacterBundleOverlayRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeExtendCharacterBundleFromContent = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCharacterBundleOverlayFromContentRequest,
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
/// timing; its weights replace the instance's own and its clips' for those
/// eight targets.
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
/// weights and its clips'.
pub type NativeClearCharacterPortrait = unsafe extern "C" fn(
    *mut c_void,
    NativeAnimationInstanceHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;

/// Where a body's eyes look, relative to its head, in degrees: `yaw`
/// toward the body's left, `pitch` up, within the bundle's
/// `eyeLookLimitsDeg`. The Engine turns the body's eye joints over its
/// clips and pose controls; a portrait's eye dart adds to it, and the sum
/// is held within the limits too. 0 and 0 looks ahead. An instance whose
/// mesh is not a body with eyes is refused with `CSHARP_CHARACTERS_GAZE`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterGazeRequest {
    pub instance: NativeAnimationInstanceHandle,
    pub yaw_degrees: f32,
    pub pitch_degrees: f32,
}

pub type NativeSetCharacterGaze = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCharacterGazeRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;

/// One of a ready body's soft garments, `index` below its `soft_garments`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterSoftGarmentRequest {
    pub body: NativeRenderResourceHandle,
    pub index: u32,
}

/// One vertex of a soft garment: where it rests in the body's model space
/// (the clip pack's rest the body was fitted to), its texture coordinate,
/// and how firmly the garment pins it to a joint (0 free cloth to 1 held).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCharacterSoftParticle {
    pub position: NativeVec3,
    pub uv: NativeVec2,
    pub pin_weight: f32,
}

/// Three particle indices, wound outward.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCharacterSoftTriangle {
    pub a: u32,
    pub b: u32,
    pub c: u32,
}

/// A soft garment as a surface for `SoftBodies`: its slot and garment id,
/// its particles and triangles, and the particles it pins, each held at an
/// offset in a joint's frame (`ReadJoints` index) ready for
/// `SetSoftBodyJointAttachments` without capturing offsets. `slot`, `id`
/// and the arrays point into Characters bridge storage until the next call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterSoftGarmentResult {
    pub slot: NativeUtf8Slice,
    pub id: NativeUtf8Slice,
    pub particles: *const NativeCharacterSoftParticle,
    pub particles_len: usize,
    pub triangles: *const NativeCharacterSoftTriangle,
    pub triangles_len: usize,
    pub attachments: *const NativeDynamicsSoftBodyJointAttachment,
    pub attachments_len: usize,
}

pub type NativeReadCharacterSoftGarment = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCharacterSoftGarmentRequest,
    *mut NativeCharacterSoftGarmentResult,
    *mut NativeOperationErrorReceipt,
) -> i32;

/// A material of the caller's that draws one of a body's soft garments as
/// the body would bake it, on the bundle's texture for the garment: the
/// caller destroys it, and the texture is the bundle's, retired with it.
pub type NativeCreateCharacterSoftGarmentMaterial = unsafe extern "C" fn(
    *mut c_void,
    *const NativeCharacterSoftGarmentRequest,
    *mut NativeMaterialHandle,
    *mut NativeOperationErrorReceipt,
) -> i32;

/// The `Characters` service family.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharactersApi {
    pub context: *mut c_void,
    pub open_bundle: NativeOpenCharacterBundle,
    pub open_bundle_from_content: NativeOpenCharacterBundleFromContent,
    pub extend_bundle: NativeExtendCharacterBundle,
    pub extend_bundle_from_content: NativeExtendCharacterBundleFromContent,
    pub close_bundle: NativeCloseCharacterBundle,
    pub generate_recipe: NativeGenerateCharacterRecipe,
    pub create_body: NativeCreateCharacterBody,
    pub read_body: NativeReadCharacterBody,
    pub set_portrait: NativeSetCharacterPortrait,
    pub clear_portrait: NativeClearCharacterPortrait,
    pub set_gaze: NativeSetCharacterGaze,
    pub read_soft_garment: NativeReadCharacterSoftGarment,
    pub create_soft_garment_material: NativeCreateCharacterSoftGarmentMaterial,
    pub destroy_soft_garment_material: NativeDestroyMaterial,
}
