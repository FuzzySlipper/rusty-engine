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

/// Something a scene may hold that a setting is about, and nothing else: the
/// player is not asked about shadows of a backdrop the game does not have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SceneKind {
    Backdrop,
    Clouds,
    /// Scenes of cubes, whose far cubes can be drawn wider.
    Cubes,
    Fog,
    Garments,
    Heightfields,
    /// Cubes whose materials have relief.
    Relief,
    SplatCharacters,
    VoxelVolumes,
}

/// The kinds a scene has held.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Vec<SceneKind>", into = "Vec<SceneKind>")]
pub struct SceneKinds(u16);

impl SceneKinds {
    const ALL: [SceneKind; 9] = [
        SceneKind::Backdrop,
        SceneKind::Clouds,
        SceneKind::Cubes,
        SceneKind::Fog,
        SceneKind::Garments,
        SceneKind::Heightfields,
        SceneKind::Relief,
        SceneKind::SplatCharacters,
        SceneKind::VoxelVolumes,
    ];

    pub fn add(&mut self, kind: SceneKind) {
        self.0 |= 1 << kind as u16;
    }

    pub fn has(self, kind: SceneKind) -> bool {
        self.0 & (1 << kind as u16) != 0
    }

    pub fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl From<Vec<SceneKind>> for SceneKinds {
    fn from(kinds: Vec<SceneKind>) -> Self {
        let mut all = Self::default();
        for kind in kinds {
            all.add(kind);
        }
        all
    }
}

impl From<SceneKinds> for Vec<SceneKind> {
    fn from(kinds: SceneKinds) -> Self {
        let held = SceneKinds::ALL.into_iter();
        held.filter(|kind| kinds.has(*kind)).collect()
    }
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
    /// What the scene has held since the renderer started.
    pub drawn: SceneKinds,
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
    /// The ray-traced settings' `NoRayQueries` is only this device's: the
    /// GPU traces rays on Vulkan, and the device was made before a
    /// ray-traced setting was selected. They draw after a restart.
    pub ray_queries_after_restart: bool,
}
