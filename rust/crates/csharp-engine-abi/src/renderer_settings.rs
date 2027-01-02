use std::ffi::c_void;

use serde::{Deserialize, Serialize};

use crate::{NativeOperationErrorReceipt, NativeUtf8Slice};

/// Which pass darkens where surfaces meet.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeAmbientOcclusionMode {
    Disabled = 0,
    /// From the view's depth: what the view shows occludes.
    ScreenSpace = 1,
    /// From the voxel chunks' distance fields: the world around a surface
    /// occludes, on screen or off. Needs compute shaders; a device without
    /// them takes the screen-space pass.
    DistanceField = 2,
    /// Short rays against the ray scene: everything shown occludes, on
    /// screen or off. A device made without ray queries takes the
    /// screen-space pass.
    RayTraced = 3,
}

/// How the primary destination (the streamed frame or the window) smooths
/// its edges: samples per pixel, or a temporal stage, which gathers
/// jittered frames drawn at the render scale into the output and excludes
/// MSAA: the Engine's TAAU (`Temporal`), or NVIDIA DLSS (`Dlss`) on RTX
/// GPUs in builds with it, which draws TAAU where refused. Offscreen camera
/// targets and image captures are single-sample and never temporal. A
/// software adapter refuses a temporal stage and draws without
/// anti-aliasing.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeAntialiasing {
    Off = 0,
    Msaa2 = 2,
    Temporal = 3,
    Msaa4 = 4,
    Dlss = 5,
}

/// How finely volumetric fog is computed: off (the analytic distance fog
/// alone), or a froxel grid lit by the scene's lights and shadows at low or
/// high resolution. Needs compute shaders on a GPU; a software adapter draws
/// without it.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeVolumetricFogQuality {
    Off = 0,
    Low = 1,
    High = 2,
}

/// How the sky's clouds are drawn: the flat layer, or raymarched clouds
/// with thickness at low or high quality. A software adapter draws the flat
/// layer.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeVolumetricCloudsQuality {
    Off = 0,
    Low = 1,
    High = 2,
}

/// How water and reflecting materials (`NativeMaterialRequest`
/// `screen_reflection`) reflect the scene: the sky's light and the probes
/// alone, or also what the view shows, marched across the view's depth at
/// low (the default) or high quality. A software adapter, or a device that
/// binds too few textures, reflects the sky and probes alone.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeScreenReflectionsQuality {
    Off = 0,
    Low = 1,
    High = 2,
}

/// Where indirect light comes from: the probe volume and the sky's light,
/// or rays traced from each pixel and denoised by DLSS Ray Reconstruction.
/// Refused, the probes and the sky's light draw.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeGlobalIllumination {
    Off = 0,
    RayTraced = 1,
}

/// How the desktop window shows: a window of its own size, maximized
/// within the monitor's work area, or borderless fullscreen, covering the
/// monitor at the desktop's resolution. Streamed output has no window.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeWindowMode {
    Windowed = 0,
    Maximized = 1,
    Fullscreen = 2,
}

/// The renderer's settings: which pipeline features draw and at what
/// quality. The product manifest supplies the initial values
/// (`RustyEngineProduct*` properties); `Set` replaces them all from the next
/// frame and `Read` returns what draws.
#[repr(C)]
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct NativeRendererSettingsRequest {
    /// Render shadow maps for lights whose shadow intent requests them.
    pub shadows: bool,
    /// With `shadows`, the brightest casting sun also shadows the backdrop
    /// (`CameraView.SetBackdrop`) through cascades of its own.
    pub backdrop_shadows: bool,
    /// With `shadows`, the suns' shadow maps hold to the world while the
    /// camera moves, in up to five squares about it that reach the light's
    /// range, instead of being fitted to each view.
    pub steady_sun_shadows: bool,
    /// With `shadows`, the ground of the heightfields the world draws
    /// (`engine.Heightfield`) shades what lies past that sun's cascades,
    /// from as far as the ground goes: under a low sun a ridge's shadow is
    /// kilometres long.
    pub heightfield_shadows: bool,
    /// At most this many shadow layers at once, the requesting lights chosen
    /// by priority then distance from the camera; 0 for no limit.
    pub shadow_budget: u32,
    pub ambient_occlusion: NativeAmbientOcclusionMode,
    /// 0 draws without occlusion; 1 is the full occlusion. Finite, at least
    /// 0.
    pub ambient_occlusion_strength: f32,
    /// How far a surface darkens its neighbours, in world units. Finite,
    /// above 0.
    pub ambient_occlusion_radius: f32,
    pub antialiasing: NativeAntialiasing,
    /// The fraction of the streamed frame's or window's size the world,
    /// viewmodel, labels and effects draw at before being upscaled into it:
    /// 0.33 to 1. Under `Temporal` or `Dlss`, 1 is native-resolution
    /// anti-aliasing (DLAA under `Dlss`) and 0.67, 0.58, 0.5 and 0.33 are
    /// the quality, balanced, performance and ultra performance modes.
    pub render_scale: f32,
    /// Window output waits for the display's refresh before presenting.
    pub vsync: bool,
    /// How the window shows. The request follows the window: a remembered
    /// mode it reopened in, or one the player chose through the window
    /// manager, becomes the requested mode.
    pub window_mode: NativeWindowMode,
    /// Bin each world view's lights into view-frustum clusters before
    /// shading, instead of shading every light per fragment.
    pub clustered_lighting: bool,
    /// Test each view's opaque parts against its frustum on the GPU and draw
    /// them indirectly, instead of building the draw list on the CPU.
    pub gpu_culling: bool,
    /// Drop opaque parts and scattered copies (grass, plants, trees) hidden
    /// behind each world view's opaque depth before they draw.
    pub occlusion_culling: bool,
    /// Light the fog medium and fog volumes (`CameraView.SetVolumetricFog`,
    /// `SetFogVolume`) in a froxel grid.
    pub volumetric_fog: NativeVolumetricFogQuality,
    /// Draw the cloud layer raymarched, with thickness.
    pub volumetric_clouds: NativeVolumetricCloudsQuality,
    /// Water and reflecting materials reflect what the view shows, in
    /// screen space.
    pub screen_reflections: NativeScreenReflectionsQuality,
    /// The sun's shadows traced as rays in place of its shadow maps, on a
    /// device made while it is on (a GPU with ray queries).
    pub ray_traced_shadows: bool,
    pub global_illumination: NativeGlobalIllumination,
    /// The standard shade stage widens a surface's specular roughness by how
    /// fast its shading normal turns across the pixel, so glossy highlights
    /// on ripples and curves do not pop between pixels. On by default.
    pub specular_antialiasing: bool,
    /// How many levels sharper (negative) or softer (positive) than its
    /// footprint a minified splat card reads its atlas, for every splat
    /// card asset: −2 to 1, drawn clamped there. 0 is the smoothest and
    /// shimmers least; the default, −0.5, keeps a far figure's eyes and ink.
    pub splat_card_level_bias: f32,
    /// The light the sun, lamps and spots send straight to the world's
    /// opaque surfaces, each reached by rays in place of its shadow map, on
    /// a device made while it is on (a GPU with ray queries).
    pub ray_traced_direct_light: bool,
    /// What reflects the scene (water, and a material's
    /// `screen_reflection`) sends a ray where the view does not show what it
    /// mirrors, on a device made while it is on (a GPU with ray queries).
    pub ray_traced_reflections: bool,
    /// Voxel bodies may be drawn as volumes. Off, every one is drawn as
    /// `VoxelBodyDrawing::Meshes`, whatever its presentation asks for: a
    /// third of the cost or less on a slow GPU. On by default; the player's
    /// Low preset turns it off.
    pub voxel_volumes: bool,
    /// How small the cubes of a voxel scene may get on the screen, in pixels: where they would be smaller, it draws
    /// cubes twice as wide, and farther out twice as wide again, up to 32
    /// times. At a render scale under 1 none is drawn smaller than a pixel
    /// drawn, whatever this says. 2 by default; 0 draws every cube. It is
    /// measured from the camera of the lowest-ordered primary view, by its
    /// field of view. Collision and picking keep every cube.
    /// Reconstructed materials take
    /// [`crate::NativeVoxelSceneLevelOfDetailRequest`] instead, and so do the
    /// chunks of a scene with terrain layers.
    pub smallest_cube: u32,
    /// The loose vertices of one near character's garments (a GLB's `_HELD`
    /// primitives, `CharacterBodyRequest.SolvedSlots`) move as cloth, on a
    /// GPU with 16-bit floats in shaders. The rest follow the skeleton.
    pub garment_solving: bool,
    /// Cubes near the viewer show the relief their materials have
    /// (`NativeCubeReliefRequest`). On by default.
    pub surface_relief: bool,
}

/// Why the device draws a setting differently from the request.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeRendererSettingRefusal {
    None = 0,
    NoComputeShaders = 1,
    NoIndirectDraws = 2,
    UnsupportedSampleCount = 3,
    /// Streamed output has no display to synchronise with.
    NoDisplay = 4,
    /// The window's display can present only in step with its refresh, so
    /// vsync stays on.
    VsyncOnly = 5,
    /// A software adapter draws without this GPU-only feature.
    SoftwareAdapter = 6,
    /// The device binds too few textures per shader stage for the feature.
    TooFewTextureBindings = 7,
    /// This build of the Engine does not have the feature (DLSS).
    NotBuilt = 9,
    /// The adapter cannot run the feature (DLSS off NVIDIA RTX GPUs).
    UnsupportedAdapter = 10,
    /// The feature's library failed to start on this device (DLSS).
    InitializationFailed = 11,
    /// The adapter has no ray queries (the ray-traced settings).
    NoRayQueries = 12,
    /// The feature draws only under DLSS antialiasing (global illumination).
    NeedsDlss = 13,
    /// The adapter has no 16-bit floats in shaders.
    NoHalfFloats = 14,
}

/// What the renderer draws with: the product's last request (the manifest's
/// values until the product sets others), without the player's video
/// options; the settings in effect, with the player's options over the
/// request and the device's refusals; and each refusal.
#[repr(C)]
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct NativeRendererSettingsReadout {
    pub requested: NativeRendererSettingsRequest,
    pub effective: NativeRendererSettingsRequest,
    pub ambient_occlusion_refusal: NativeRendererSettingRefusal,
    pub antialiasing_refusal: NativeRendererSettingRefusal,
    pub vsync_refusal: NativeRendererSettingRefusal,
    pub window_mode_refusal: NativeRendererSettingRefusal,
    pub clustered_lighting_refusal: NativeRendererSettingRefusal,
    pub gpu_culling_refusal: NativeRendererSettingRefusal,
    pub occlusion_culling_refusal: NativeRendererSettingRefusal,
    pub volumetric_fog_refusal: NativeRendererSettingRefusal,
    pub volumetric_clouds_refusal: NativeRendererSettingRefusal,
    pub screen_reflections_refusal: NativeRendererSettingRefusal,
    pub ray_traced_shadows_refusal: NativeRendererSettingRefusal,
    pub global_illumination_refusal: NativeRendererSettingRefusal,
    pub ray_traced_direct_light_refusal: NativeRendererSettingRefusal,
    pub ray_traced_reflections_refusal: NativeRendererSettingRefusal,
    /// `SoftwareAdapter` where walking a volume's cells costs several times
    /// what a mesh does: voxel bodies are all meshes there.
    pub voxel_volumes_refusal: NativeRendererSettingRefusal,
    /// Product shaders on the cells of a voxel volume, which no setting asks
    /// for: `TooFewTextureBindings` on a device that cannot bind what they
    /// need. Bodies drawn `VoxelBodyDrawing::Automatic` are meshes there where
    /// a cell has one; one drawn `Volume` has the standard shading.
    pub voxel_volume_shaders_refusal: NativeRendererSettingRefusal,
    pub garment_solving_refusal: NativeRendererSettingRefusal,
    /// The sea (`Ocean.Show`), which no setting asks for: `NoComputeShaders`
    /// on a device that draws none, whether or not one is shown. The sea's
    /// heights and what floats on it are the same there.
    pub ocean_refusal: NativeRendererSettingRefusal,
}

/// How a renderer setting is chosen.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeRendererSettingKind {
    /// On or off: its values are `true` and `false`.
    Toggle = 0,
    /// One of named values (`NativeRendererSettingChoiceReadout`).
    Choice = 1,
    /// A number from `min` to `max` in `step`s, in `unit`.
    Range = 2,
}

/// One renderer setting as the catalogue describes it, for a product's own
/// menu (`RendererSettings.Describe`). Values are in their text form, as the
/// video options and `rusty-scene-render --choose` write them: `true`, a
/// choice's value such as `4x` or `none`, or a number.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeRendererSettingOptionReadout {
    /// Stable identity: the video options' key for it.
    pub id: NativeUtf8Slice,
    pub label: NativeUtf8Slice,
    /// Display, Quality, Lighting or Advanced.
    pub group: NativeUtf8Slice,
    pub description: NativeUtf8Slice,
    pub kind: NativeRendererSettingKind,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub unit: NativeUtf8Slice,
    /// The Engine's default value.
    pub engine_default: NativeUtf8Slice,
    /// What the product asked for (its manifest's value until it sets
    /// another), without the player's video options.
    pub requested: NativeUtf8Slice,
    /// What draws.
    pub value: NativeUtf8Slice,
    /// Why the device draws it otherwise (`None` when it draws as asked).
    pub refusal: NativeRendererSettingRefusal,
    /// A change takes effect only when the product restarts.
    pub restart: bool,
    /// Whether it is cheap or dear, and when: a sentence for a player.
    pub cost: NativeUtf8Slice,
}

/// One named value of a `Choice` setting.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeRendererSettingChoiceReadout {
    pub option_id: NativeUtf8Slice,
    pub value: NativeUtf8Slice,
    pub label: NativeUtf8Slice,
}

/// The renderer settings catalogue: every setting in a menu's order, and
/// the choices of those that have them. Borrowed until the next call on this
/// service; the generated binding copies it before returning to C#.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeRendererSettingsCatalogueResult {
    pub options: *const NativeRendererSettingOptionReadout,
    pub options_len: usize,
    pub choices: *const NativeRendererSettingChoiceReadout,
    pub choices_len: usize,
}

pub type NativeDescribeRendererSettings = unsafe extern "C" fn(
    context: *mut c_void,
    catalogue: *mut NativeRendererSettingsCatalogueResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadRendererSettings = unsafe extern "C" fn(
    context: *mut c_void,
    readout: *mut NativeRendererSettingsReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetRendererSettings = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeRendererSettingsRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

/// Renderer settings: read what draws, and select the pipeline features and
/// quality the renderer draws with.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeRendererSettingsApi {
    pub context: *mut c_void,
    pub read: NativeReadRendererSettings,
    pub set: NativeSetRendererSettings,
    pub describe: NativeDescribeRendererSettings,
}
