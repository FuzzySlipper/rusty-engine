//! What a renderer says of its settings: those in effect and why the device
//! refused the others. `render-wgpu` fills it in; the hosts read it for the
//! product and for the player's video options.

use serde::{Deserialize, Serialize};

use crate::{RendererSettingsDescriptor, RendererSettingsOverrides};

/// Why the device cannot realize a setting as asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SettingRefusal {
    /// The adapter has no compute shaders.
    NoComputeShaders,
    /// The adapter cannot draw from GPU-written indirect arguments.
    NoIndirectDraws,
    /// The primary destination's formats cannot multisample at that count.
    UnsupportedSampleCount,
    /// The display can present only in step with its refresh, so vsync stays
    /// on.
    VsyncOnly,
    /// A software adapter draws without the feature (a GPU-only feature,
    /// docs/verification.md#gpu-verification).
    SoftwareAdapter,
    /// The device binds too few textures per shader stage for the feature.
    TooFewTextureBindings,
    /// This build of the Engine does not have the feature (DLSS, built only
    /// with render-wgpu's `dlss` feature).
    NotBuilt,
    /// The adapter cannot run the feature (DLSS off NVIDIA RTX GPUs).
    UnsupportedAdapter,
    /// The feature's library failed to start on this device (DLSS's NGX).
    InitializationFailed,
    /// The adapter has no ray queries, or not the binding arrays the
    /// ray-traced settings read materials through.
    NoRayQueries,
    /// The feature draws only in `Antialiasing::Dlss` frames: their Ray
    /// Reconstruction denoises it.
    NeedsDlss,
    /// The adapter has no 16-bit floats in shaders.
    NoHalfFloats,
}

/// Why the renderer cannot read its own GPU state back when asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReadbackRefusal {
    /// The device hands bytes back only after the caller has returned to
    /// its event loop (a browser's WebGPU), and the readback needs them at
    /// once.
    NoBlockingWait,
}

/// The settings in effect and what the device refused: what a product
/// reads back through `RendererSettings`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RendererSettingsReadout {
    /// What is asked of the device: the product's request with the
    /// player's choices over it.
    pub requested: RendererSettingsDescriptor,
    /// What the product (or its manifest) asked for.
    pub product: RendererSettingsDescriptor,
    /// The player's choices (video options), applied over the product's.
    pub player: RendererSettingsOverrides,
    /// What draws: the request with each refused setting replaced by what
    /// the device does instead. A request whose pipelines are being made
    /// while a level draws is not in effect until they are in.
    pub effective: RendererSettingsDescriptor,
    pub ambient_occlusion: Option<SettingRefusal>,
    pub antialiasing: Option<SettingRefusal>,
    pub vsync: Option<SettingRefusal>,
    pub clustered_lighting: Option<SettingRefusal>,
    pub gpu_culling: Option<SettingRefusal>,
    pub occlusion_culling: Option<SettingRefusal>,
    pub volumetric_fog: Option<SettingRefusal>,
    pub volumetric_clouds: Option<SettingRefusal>,
    pub screen_reflections: Option<SettingRefusal>,
    pub ray_traced_shadows: Option<SettingRefusal>,
    pub ray_traced_direct_light: Option<SettingRefusal>,
    pub ray_traced_reflections: Option<SettingRefusal>,
    pub global_illumination: Option<SettingRefusal>,
    pub garment_solving: Option<SettingRefusal>,
    /// Anisotropic filtering of mipmapped material textures, which no
    /// setting asks for: a software adapter samples them trilinear
    /// (`SoftwareAdapter`).
    pub anisotropic_filtering: Option<SettingRefusal>,
    /// A software adapter walks a volume's cells at several times a mesh's
    /// cost (`SoftwareAdapter`), so voxel bodies are meshes there. A
    /// [`crate::VoxelVolume`] it is given still draws.
    pub voxel_volumes: Option<SettingRefusal>,
    /// Product shaders on a volume's cells, which no setting asks for: a
    /// device that binds too few textures for them draws those cells with the
    /// standard shading (`TooFewTextureBindings`), and a body with such cells
    /// is better a mesh there.
    pub voxel_volume_shaders: Option<SettingRefusal>,
    /// The sea (`SetOcean`), which no setting asks for: its waves need
    /// compute shaders.
    pub ocean: Option<SettingRefusal>,
    /// The fog regions' cells read back (`render_wgpu`'s `Renderer::read_fog_field`), which
    /// no setting asks for: refused, a renderer rebuilt for a rebaseline
    /// and a snapshot start their regions at rest.
    pub fog_field_readback: Option<ReadbackRefusal>,
    /// A scene of cubes has been drawn, which `smallest_cube` is about.
    pub cubes: bool,
    /// The ray-traced settings' `NoRayQueries` is only this device's: the
    /// GPU traces rays on Vulkan, and the device was made before a
    /// ray-traced setting was selected. They draw after a restart.
    pub ray_queries_after_restart: bool,
}
