//! The Engine's wgpu renderer over the retained `PresentationWorld`.
//!
//! The runtime applies the deltas `PresentationWorld::apply` returns (a fresh
//! renderer applies the world's snapshot frame first), installs the committed
//! camera composition, then renders it into an offscreen target or a window
//! surface. Output image jobs render their frozen frame in isolation. There is
//! no serialization, realizer layer or mirrored contract between the retained
//! model and the GPU.
//!
//! Inside, the renderer is typed handle-keyed tables (see [`tables`]) and a
//! fixed pass pipeline (see `frame` and `composition`): apply deltas,
//! propagate dirty transforms, upload changed rows, then per view pass build
//! the draw list and encode it, then present or read back. It has no scheduler, plugin registration, generic
//! query layer or second retained world, and it neither validates nor
//! sequences product mutations.
//!
//! Only this crate may depend on wgpu (`scripts/dependency_boundary_check.py`);
//! no wgpu type appears in its public API.
//!
//! Unsafe code is denied everywhere but `ray_scene`, which holds the
//! experimental ray-query opt-in and the wgpu-hal calls the ray scene needs
//! (`tests/unsafe_code.rs`).

#![deny(unsafe_code)]

mod ambient_occlusion;
mod animated;
mod apply;
mod batch;
mod camera;
mod capture;
mod cloud_march;
mod compose;
mod composition;
mod convert;
mod culling;
mod decals;
mod distance_fields;
mod dlss;
mod draw_args;
mod driver;
mod effects;
mod finish;
mod fog_regions;
mod frame;
mod ghost;
mod glb;
mod gpu;
mod image_effect;
mod impostor;
mod inspection;
mod labels;
mod layers;
mod light_clusters;
mod mesh_pool;
mod motion;
mod occlusion;
mod overlays;
mod particles;
mod parts_rigs;
mod pipelines;
mod post;
mod precipitation;
mod prepare;
mod primitives;
mod probes;
mod ray_gi;
mod ray_scene;
mod ray_shadows;
mod resources;
mod scatter;
mod scatter_select;
mod shaders;
mod shadows;
mod skin;
mod sky_light;
mod splats;
mod stars;
mod surface;
mod tables;
mod target;
mod texture_period;
mod timing;
mod upscale;
mod variants;
mod video;
mod volumetric_fog;
mod voxel;
mod water;
#[cfg(feature = "ui-overlay")]
pub mod web;

use std::collections::HashMap;
use std::task::Poll;

/// The clock the renderer times its own work with. A browser module has no
/// `std::time::Instant`; there it is the page's `performance.now()`.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use std::time::Instant;
#[cfg(target_arch = "wasm32")]
pub(crate) use web_time::Instant;

use render_model::{
    AmbientOcclusionMode, Antialiasing, IndirectLightDescriptor, RendererSettingsDescriptor,
    RendererSettingsOverrides,
};

/// The CPU-side realization vocabulary, for readers that need exactly the
/// geometry and materials the renderer draws without a device
/// (`render-export`): decoded animated GLBs, mesh streams, built-in
/// primitives and slot colours. Values cross as plain arrays; glam stays
/// private to this crate.
pub mod cpu {
    pub use crate::animated::{decode_animated_asset, joint_nodes};
    pub use crate::apply::slot_color;
    pub use crate::convert::rotation_facing;
    pub use crate::glb::{
        Channel, GlbAlpha, GlbClip, GlbMaterial, GlbModel, GlbNode, GlbPrimitive, GlbSkin,
        GlbTexture, Interp, Path, Trs,
    };
    pub use crate::pipelines::VERTEX_FLOATS;
    pub use crate::primitives::{builtin, line, Geometry};
    pub use crate::resources::{mesh_streams, DecodedImage, MeshStreams};
    pub use crate::tables::Builtin;
}

pub use ambient_occlusion::{AmbientOcclusion, AmbientOcclusionPath, AmbientOcclusionReadout};
pub use animated::AnimationFact;
pub use apply::ApplyIssue;
pub use camera::CameraSampleReadout;
pub use composition::{DrawnCamera, TargetReadout, TargetStatus, ViewCompositionReadout};
pub use culling::GpuCullingReadout;
pub use decals::DecalReadout;
pub use distance_fields::DistanceFieldReadout;
pub use driver::{
    Capture, CommittedCall, PresentationLead, PrimaryCamera, SceneChange, SceneDriver, SceneFrame,
    SceneState, SceneView,
};
pub use effects::PartsRigGridReadout;
pub use frame::FrameStats;
pub use impostor::ImpostorReadout;
pub use occlusion::OcclusionReadout;
pub use prepare::PreparationReadout;
pub use ray_gi::RayGiReadout;
pub use ray_scene::{ProbeHit, ProbeRay, RaySceneReadout};
pub use scatter_select::ScatterSelectionReadout;
pub use splats::SplatReadout;

/// Scatter patches taken in since the renderer was made (cumulative: read
/// twice and subtract): the patches and copies created, the CPU time
/// spent turning them into drawable parts, and the bytes of GPU rows
/// those parts upload.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScatterUploadReadout {
    pub patches: u64,
    pub copies: u64,
    pub apply_microseconds: u64,
    pub row_bytes: u64,
}
pub use fog_regions::{FogField, FogFieldRegion};
pub use ghost::GhostPlateReadout;
pub use gpu::{AdapterSummary, ComputeLimits, Gpu, GpuError};
pub use inspection::InspectionView;
pub use light_clusters::LightClusterReadout;
pub use motion::MotionFrame;
pub use overlays::{
    CollisionShown, Guide, LandmarkDrawn, LandmarkMeasure, LandmarkSetReadout, OverlayLine,
    OverlaySetReadout, OverlayShown, PLAYER_VIEW,
};
pub use particles::EntityPositions;
pub use probes::{bake_indirect_light_in, BakeWorker, Baker, IndirectLightReadout};
pub use render_model::{ReadbackRefusal, RendererSettingsReadout, SettingRefusal};
pub use resources::{decode_png_rgba, encode_png, NoResources, ResourceSource, SharedBytes};
pub use surface::{PresentSkip, SurfaceFrame, WindowSurface};
pub use target::OffscreenTarget;
pub use timing::GpuPassTiming;
pub use upscale::{FrameResolution, UpscaleMethod};
pub use video::{VideoFact, VideoFailure};
pub use volumetric_fog::VolumetricFogReadout;

use pipelines::{Layouts, Pipelines};
use shaders::{Entry, Features};
use tables::{Builtin, GpuMesh, GpuTexture, Tables};

/// The default world rig: a hemisphere light and a key light at (5, 8, 6),
/// unless the product disables it.
pub(crate) const NEUTRAL_HEMISPHERE_INTENSITY: f32 = 2.4;
/// Hemisphere ground colour 0x263238, sRGB.
pub(crate) const NEUTRAL_GROUND_SRGB: [f32; 3] = [38.0 / 255.0, 50.0 / 255.0, 56.0 / 255.0];
pub(crate) const NEUTRAL_KEY_INTENSITY: f32 = 2.2;
pub(crate) const NEUTRAL_KEY_POSITION: [f32; 3] = [5.0, 8.0, 6.0];
/// The viewmodel rig's key light, in camera-local coordinates
/// (a key light at (2, 3, 2)).
pub(crate) const NEUTRAL_VIEWMODEL_KEY_POSITION: [f32; 3] = [2.0, 3.0, 2.0];
/// Clear colour with no background or sky selected: 0x101820, sRGB.
pub(crate) const DEFAULT_CLEAR_SRGB: [f32; 3] = [16.0 / 255.0, 24.0 / 255.0, 32.0 / 255.0];

/// The sRGB transfer function, as an sRGB texture is decoded. The C# SDK's
/// `Color.SrgbToLinear` is the same (`scripts/fixtures/ColorSpaceChecks.cs`
/// pins it at these values).
pub(crate) fn srgb_to_linear(value: f32) -> f32 {
    if value <= 0.040_45 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

#[cfg(test)]
#[test]
fn srgb_decodes_as_the_sdk_helper_does() {
    for (srgb, linear) in [
        (0.0, 0.0),
        (0.040_45, 0.003_130_805),
        (0.5, 0.214_041_14),
        (1.0, 1.0),
    ] {
        assert!(
            (srgb_to_linear(srgb) - linear).abs() <= 1e-6,
            "{srgb} decodes to {}",
            srgb_to_linear(srgb)
        );
    }
}

/// What the renderer's GPU passes report, for diagnostics and evidence
/// (`engine.renderer`, `rusty-scene-render`). A pass that is timed adds its
/// [`GpuPassTiming`] to `passes`, so every pass reports its cost the same way.
#[derive(Debug, Clone, PartialEq)]
pub struct GpuReadout {
    /// The device has timestamp queries, so the passes are timed.
    pub timestamps: bool,
    pub limits: ComputeLimits,
    /// The timed passes, in frame order.
    pub passes: Vec<GpuPassTiming>,
    pub ambient_occlusion: AmbientOcclusionReadout,
    /// The chunk field atlas the `DistanceField` occlusion path traces.
    pub distance_fields: DistanceFieldReadout,
    pub light_clusters: LightClusterReadout,
    pub gpu_culling: GpuCullingReadout,
    /// The per-copy selection of scatter runs (`scatter_select.rs`): the
    /// last world view's, and the last backdrop view's.
    pub scatter_selection: ScatterSelectionReadout,
    pub backdrop_scatter_selection: ScatterSelectionReadout,
    /// The impostors baked (`impostor.rs`).
    pub impostors: ImpostorReadout,
    /// The occlusion test of opaque parts and selected scatter copies
    /// (`occlusion.rs`).
    pub occlusion: OcclusionReadout,
    /// The indirect light volume (`probes.rs`).
    pub indirect_light: IndirectLightReadout,
    /// The volumetric fog the last world view drew (`volumetric_fog.rs`).
    pub volumetric_fog: volumetric_fog::VolumetricFogReadout,
    /// The backdrop the last world view drew, if it drew one.
    pub backdrop: Option<BackdropReadout>,
    /// How wet the scene's surfaces are, and how frozen their puddles
    /// (`lighting.wgsl` `wet_under`).
    pub wetness: Option<render_model::WetnessDescriptor>,
    /// The snow lying on the scene's surfaces (`lighting.wgsl` `snowed`).
    pub snow: Option<render_model::SnowDescriptor>,
    /// The projected decals (`decals.rs`).
    pub decals: DecalReadout,
    /// Parts rigs on a screen-pixel grid: drawn as blocks, or smooth where
    /// the scratch image had no room (`effects/grid.rs`).
    pub parts_rig_grid: PartsRigGridReadout,
    /// Gaussian splats drawn over the last frame: runs, instances and
    /// Gaussians, or why this device draws none (`splats.rs`).
    pub splats: SplatReadout,
    /// The last primary frame's resolutions and the upscale stage that
    /// brought its picture to the output, if one ran (`upscale.rs`).
    pub upscale: UpscaleReadout,
    /// Why DLSS does not draw, while the settings ask for it.
    pub dlss: Option<DlssRefusal>,
    /// Why Ray Reconstruction does not draw, while it is asked for.
    pub ray_reconstruction: Option<DlssRefusal>,
    /// Why the device was lost, once it has been ([`Gpu::lost`]).
    pub device_lost: Option<String>,
    /// The ray scene, while it is asked for (`ray_scene.rs`).
    pub ray_scene: Option<RaySceneReadout>,
    /// Ray-traced global illumination, while it draws (`ray_gi.rs`).
    pub ray_gi: Option<RayGiReadout>,
    /// Why the guide targets inspection asks for (`OverlayShown::guide`)
    /// are not drawn on this device, while it asks (`motion.rs`).
    pub guides_refused: Option<String>,
}

/// The last primary frame's render and output resolutions, and its upscale
/// stage (`GpuReadout::upscale`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UpscaleReadout {
    pub resolution: FrameResolution,
    pub method: Option<UpscaleMethod>,
}

/// Why DLSS draws no frame while asked for (`Antialiasing::Dlss`), as the
/// readout's refusal names it and in NGX's words where it has them
/// (`dlss.rs`); TAAU draws in its place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DlssRefusal {
    pub refusal: SettingRefusal,
    pub detail: String,
}

/// The backdrop camera a world view drew its backdrop with (`SetBackdrop`):
/// its eye in backdrop units and its depth range, fitted around what the
/// backdrop shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BackdropReadout {
    pub eye: [f32; 3],
    pub near: f32,
    pub far: f32,
}

/// Host choices that are not part of the retained model.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RendererOptions {
    /// `RustyEngineProductDefaultWorldLights`: the neutral rig lights the world
    /// unless the product disables it.
    pub default_world_lights: bool,
    /// `RustyEngineProductDefaultViewmodelLights`: the neutral rig lights the
    /// viewmodel layer unless the product disables it.
    pub default_viewmodel_lights: bool,
    /// Render shadow maps for world lights whose `shadow_intent` requests
    /// them. Off by default; C# products enable it in their manifest.
    pub shadows: bool,
    /// The brightest casting sun also casts in the backdrop, through
    /// cascades fitted to each backdrop camera (`SetBackdrop`). On by
    /// default; it needs `shadows`.
    pub backdrop_shadows: bool,
    /// `RustyEngineProductShadowBudget`: at most this many shadow layers
    /// at once, the requesting lights chosen by priority then distance from
    /// the camera (`shadows::choose`); unlimited without one, but for the
    /// atlas's pages, which the device's texture array layers bound.
    pub shadow_budget: Option<u32>,
    /// Screen-space ambient occlusion on world views
    /// (`renderer.lighting.ambientOcclusion` in a product's manifest). Off by
    /// default.
    pub ambient_occlusion: AmbientOcclusion,
    /// Bin a world view's lights into a cluster grid before its pass and
    /// shade each fragment from its cluster (`light_clusters.rs`), instead of
    /// looping over every light. On by default; a device without compute
    /// shaders loops regardless.
    pub clustered_lighting: bool,
    /// Test each view's opaque parts against its frustum on the GPU and
    /// draw them indirectly (`culling.rs`), instead of building the draw
    /// list on the CPU each time the camera moves. Off by default; a device
    /// without indirect draws keeps the CPU list regardless.
    pub gpu_culling: bool,
    /// Drop a world view's opaque parts and selected scatter copies hidden
    /// behind its opaque depth (`occlusion.rs`): the world layer's opaque
    /// parts are then GPU-culled (`culling.rs`), those in the frustum unless
    /// `gpu_culling` makes every one a candidate.
    /// Off by default. A device without indirect draws tests only the
    /// copies, and one without compute, or without either, draws them all.
    pub occlusion_culling: bool,
    /// Samples per pixel of the primary destination (the offscreen primary
    /// target and the window surface): 1, 2 or 4. Offscreen render targets
    /// and captures stay single-sample.
    pub samples: u32,
    /// The temporal upscale stage (`upscale.rs`) brings the primary picture
    /// to the output, at any render scale; its primary destination is
    /// single-sample. A software adapter draws without it.
    pub temporal: bool,
    /// With `temporal`, NVIDIA DLSS draws the stage in TAAU's place
    /// (`dlss.rs`); where it is refused, TAAU draws.
    pub dlss: bool,
    /// Window output waits for the display's refresh before presenting;
    /// off presents as soon as a frame is drawn. Streamed output has no
    /// display.
    pub vsync: bool,
    /// How the desktop window shows; the window applies it
    /// (`Renderer::window_mode`). Streamed output has no window.
    pub window_mode: render_model::WindowMode,
    /// The fraction of the primary destination's size the primary views
    /// draw at, the render resolution (`upscale.rs`): 0.33 to 1.
    pub render_scale: f32,
    /// Light the volumetric fog's medium and volumes in a froxel grid
    /// (`volumetric_fog.rs`). Off by default; a device without compute
    /// shaders, or a software one, draws without it.
    pub volumetric_fog: render_model::VolumetricFogQuality,
    /// Draw the sky's cloud layer raymarched, with thickness (`sky.wgsl`
    /// `fs_clouds_volumetric`). Off by default; a software adapter draws the
    /// flat layer.
    pub volumetric_clouds: render_model::VolumetricCloudsQuality,
    /// Water and reflecting materials reflect what the view shows
    /// (`rusty::scene_reflection`), from the opaque scene's colour copy
    /// (`water.rs`). Low by default; a software adapter, or a device that
    /// cannot bind the copy, reflects the sky's light and the probes alone.
    pub screen_reflections: render_model::ScreenReflectionsQuality,
    /// Trace the brightest shadowing sun's shadows as rays against the ray
    /// scene in place of its cascades (`ray_scene.rs`, `rusty::ray`). Off
    /// by default; a device without ray queries, or a software one, draws
    /// the cascades.
    pub ray_traced_shadows: bool,
    /// `RustyEngineProductGlobalIllumination`: trace the world's indirect
    /// light (`ray_gi.rs`).
    pub global_illumination: render_model::GlobalIllumination,
    /// The standard shade stage widens a surface's specular roughness by
    /// how fast its shading normal turns across the pixel
    /// (`rusty::lighting::filtered_roughness`), so glossy highlights do not
    /// pop between pixels. On by default.
    pub specular_antialiasing: bool,
    /// How many levels sharper (negative) or softer than its footprint a
    /// minified splat card reads its atlas (`splat_cards.wgsl`
    /// `card_colour`), within `RendererSettingsDescriptor::SPLAT_CARD_LEVEL_BIAS`.
    pub splat_card_level_bias: f32,
    /// Skin animated meshes on the CPU, as a device without compute shaders
    /// does, instead of on the GPU (`skin.rs`): for comparing the two. Not
    /// a product setting.
    pub cpu_skinning: bool,
}

impl Default for RendererOptions {
    fn default() -> Self {
        Self {
            default_world_lights: true,
            default_viewmodel_lights: true,
            shadows: false,
            backdrop_shadows: true,
            shadow_budget: None,
            ambient_occlusion: AmbientOcclusion::default(),
            clustered_lighting: true,
            gpu_culling: false,
            occlusion_culling: false,
            samples: RendererSettingsDescriptor::DEFAULT.antialiasing.samples(),
            temporal: false,
            dlss: false,
            vsync: RendererSettingsDescriptor::DEFAULT.vsync,
            window_mode: RendererSettingsDescriptor::DEFAULT.window_mode,
            render_scale: RendererSettingsDescriptor::DEFAULT.render_scale,
            volumetric_fog: render_model::VolumetricFogQuality::Off,
            volumetric_clouds: render_model::VolumetricCloudsQuality::Off,
            screen_reflections: render_model::ScreenReflectionsQuality::Low,
            ray_traced_shadows: false,
            global_illumination: render_model::GlobalIllumination::Off,
            specular_antialiasing: true,
            splat_card_level_bias: RendererSettingsDescriptor::DEFAULT.splat_card_level_bias,
            cpu_skinning: false,
        }
    }
}

impl RendererOptions {
    /// These options with a product's settings realized. The Engine's own
    /// choices stay here: which occlusion path draws a mode (kept while the
    /// mode is unchanged, so a host's choice of the compute path survives),
    /// and the default light rigs.
    pub fn with_settings(mut self, settings: &RendererSettingsDescriptor) -> Self {
        self.shadows = settings.shadows;
        self.backdrop_shadows = settings.backdrop_shadows;
        self.shadow_budget = settings.shadow_budget;
        let mode = settings.ambient_occlusion.mode;
        self.ambient_occlusion = AmbientOcclusion {
            path: if self.settings().ambient_occlusion.mode == mode {
                self.ambient_occlusion.path
            } else {
                match mode {
                    AmbientOcclusionMode::Disabled => AmbientOcclusionPath::Off,
                    // The raster path draws the compute path's image and
                    // costs less on the GPUs measured (Den `compute-ao-9510`).
                    AmbientOcclusionMode::ScreenSpace => AmbientOcclusionPath::Raster,
                    AmbientOcclusionMode::DistanceField => AmbientOcclusionPath::DistanceField,
                    AmbientOcclusionMode::RayTraced => AmbientOcclusionPath::RayTraced,
                }
            },
            strength: settings.ambient_occlusion.strength,
            radius: settings.ambient_occlusion.radius,
        };
        self.samples = settings.antialiasing.samples();
        self.temporal = settings.antialiasing.temporal();
        self.dlss = settings.antialiasing == Antialiasing::Dlss;
        self.vsync = settings.vsync;
        self.window_mode = settings.window_mode;
        // Drawn within its range: past 1 the render target could outgrow the
        // device's texture size, which wgpu refuses.
        self.render_scale = settings
            .render_scale
            .clamp(RendererSettingsDescriptor::MIN_RENDER_SCALE, 1.0);
        self.clustered_lighting = settings.clustered_lighting;
        self.gpu_culling = settings.gpu_culling;
        self.occlusion_culling = settings.occlusion_culling;
        self.volumetric_fog = settings.volumetric_fog;
        self.volumetric_clouds = settings.volumetric_clouds;
        self.screen_reflections = settings.screen_reflections;
        self.ray_traced_shadows = settings.ray_traced_shadows;
        self.global_illumination = settings.global_illumination;
        self.specular_antialiasing = settings.specular_antialiasing;
        self.splat_card_level_bias = drawn_card_level_bias(settings.splat_card_level_bias);
        self
    }

    /// The settings these options realize, as a product reads them back.
    pub fn settings(&self) -> RendererSettingsDescriptor {
        RendererSettingsDescriptor {
            shadows: self.shadows,
            backdrop_shadows: self.backdrop_shadows,
            shadow_budget: self.shadow_budget,
            ambient_occlusion: render_model::AmbientOcclusionSettings {
                mode: match self.ambient_occlusion.path {
                    AmbientOcclusionPath::Off => AmbientOcclusionMode::Disabled,
                    AmbientOcclusionPath::Compute | AmbientOcclusionPath::Raster => {
                        AmbientOcclusionMode::ScreenSpace
                    }
                    AmbientOcclusionPath::DistanceField => AmbientOcclusionMode::DistanceField,
                    AmbientOcclusionPath::RayTraced => AmbientOcclusionMode::RayTraced,
                },
                strength: self.ambient_occlusion.strength,
                radius: self.ambient_occlusion.radius,
            },
            antialiasing: if self.temporal && self.dlss {
                Antialiasing::Dlss
            } else if self.temporal {
                Antialiasing::Temporal
            } else {
                Antialiasing::from_samples(self.samples).unwrap_or_default()
            },
            render_scale: self.render_scale,
            vsync: self.vsync,
            window_mode: self.window_mode,
            clustered_lighting: self.clustered_lighting,
            gpu_culling: self.gpu_culling,
            occlusion_culling: self.occlusion_culling,
            volumetric_fog: self.volumetric_fog,
            volumetric_clouds: self.volumetric_clouds,
            screen_reflections: self.screen_reflections,
            ray_traced_shadows: self.ray_traced_shadows,
            global_illumination: self.global_illumination,
            specular_antialiasing: self.specular_antialiasing,
            splat_card_level_bias: self.splat_card_level_bias,
        }
    }
}

pub struct Renderer {
    gpu: Gpu,
    /// The options in effect: `product_settings` with `player_settings` over
    /// them.
    options: RendererOptions,
    /// Options asked for while a level draws whose targets or casters the
    /// workers are making; `options` draw until they are in
    /// (`Renderer::realize_options`).
    pending_options: Option<RendererOptions>,
    /// What draws an output names its targets (`name_world_targets`); a
    /// renderer that only reads does not.
    names_targets: bool,
    /// The world sun's shadows draw as cascades while its traced target
    /// lacks variants the workers are making (`Renderer::traced_world_ready`).
    traced_waits: bool,
    product_settings: RendererSettingsDescriptor,
    player_settings: RendererSettingsOverrides,
    layouts: Layouts,
    pipelines: Vec<Pipelines>,
    tables: Tables,
    white: GpuTexture,
    /// Makes layered materials' layer arrays; its defaults are what the
    /// others bind (`layers.rs`).
    layer_builder: layers::LayerBuilder,
    builtins: HashMap<Builtin, GpuMesh>,
    unlit_material: wgpu::BindGroup,
    lit_fallback_material: wgpu::BindGroup,
    frame_buffer: wgpu::Buffer,
    /// The cloud regions (`rusty::view` binding 13), rewritten each frame.
    cloud_regions_buffer: wgpu::Buffer,
    parts_buffer: wgpu::Buffer,
    lights_buffer: wgpu::Buffer,
    lights: frame::LightRanges,
    /// The brightest enabled directional world light: the sky's sun, unless
    /// the atmosphere places one (`sky_sun`).
    sun: Option<frame::Sun>,
    /// The clouds the current view's background drew, which the sun's glow
    /// is seen through.
    sky_clouds: frame::SkyClouds,
    /// The current view's backdrop pass drew the sun's glow for bloom, kept
    /// where the backdrop leaves the sky open, which its world view uses.
    glow_kept: bool,
    /// The sky's light: the background prefiltered for the standard shader.
    sky_light: sky_light::SkyLight,
    /// The indirect light volume and the bake that keeps it current
    /// (`probes.rs`).
    probes: probes::ProbeVolume,
    /// Unbounded world lights in the last upload (`upload_lights`): the
    /// clustered path loops when they exceed its global list.
    global_lights: u32,
    /// Part ids: the world and viewmodel view lists, then each shadow
    /// layer's casters.
    instances_buffer: wgpu::Buffer,
    /// The shadow layers' caster ids are in the instance buffer.
    casters_uploaded: bool,
    /// Per view layer (world, viewmodel, backdrop): the last draw list.
    views: [Option<frame::ViewCache>; 3],
    /// The backdrop camera the last world view drew its backdrop with.
    backdrop: Option<BackdropReadout>,
    /// The volumetric clouds' reduced targets and histories, per view.
    cloud_march: cloud_march::CloudMarch,
    /// The star field's loaded catalogue and parameters (`SetStars`).
    star_field: stars::StarField,
    shadows: shadows::ShadowMaps,
    /// World lights requesting shadows, by light row.
    shadow_candidates: Vec<shadows::ShadowCandidate>,
    /// The candidates casting now.
    casting: std::collections::HashSet<render_model::RenderHandle>,
    /// The eye a shadow budget last chose from, and whether this frame chose.
    shadow_eye: glam::Vec3,
    shadows_chosen: bool,
    /// The last choice left a light out (a budget's, or the device's atlas
    /// pages'), so each frame chooses again from its first world view.
    shadows_limited: bool,
    /// Shadow layers and casters rendered since the frame began.
    shadows_rendered: (u32, u32),
    /// The frame's shadow-layer passes, first to last, in the frames that
    /// render layers.
    /// The sky's light was captured after the first primary view of this
    /// frame (`frame.rs` `capture_sky`).
    sky_captured: bool,
    shadow_timer: Option<timing::PassTimer>,
    /// The backdrop's cascades (`backdrop_shadows`), in their own passes.
    backdrop_shadow_timer: Option<timing::PassTimer>,
    /// Auto exposure adapted in this frame's first world view.
    exposure_adapted: bool,
    /// A reading draws (`PrimaryDraw::Reading`, an inspection view's
    /// capture): views read the histories the output's frames keep (the
    /// volumetric clouds', the fog's, auto exposure's) and keep none.
    reading: bool,
    frame_bind_group: wgpu::BindGroup,
    caster_bind_group: wgpu::BindGroup,
    /// The panorama and the cloud layer's uniform, or with clouds over a clear
    /// colour the uniform alone (`rebuild_sky`).
    sky_bind_group: Option<wgpu::BindGroup>,
    /// `sky_bind_group` holds a panorama to draw behind the clouds.
    sky_panorama: bool,
    /// Each moon's texture, or white, by slot.
    moon_bind_groups: [Option<wgpu::BindGroup>; render_model::MOON_SLOTS],
    /// The opaque depth (and colour) the blend pass's water surfaces read.
    water: water::WaterScene,
    /// The Engine presentation timeline animated poses advance on.
    animation_time: f64,
    /// The presentation time frames draw at (`frame.time`, clouds, wind,
    /// precipitation): `animation_time`, or up to a step past it while the
    /// world runs between calls (`Renderer::set_presentation_time`).
    presentation_time: f64,
    animation_facts: Vec<animated::AnimationFact>,
    /// Realization generation per source entity, as the runtime reads it.
    animation_generations: HashMap<u64, u64>,
    /// Animated instances whose skinned vertices hold a previous pose for
    /// the motion (`animated.rs` `settle_skinned_history`).
    skinned_settling: Vec<render_model::RenderHandle>,
    /// Skinned meshes posed on the GPU (`skin.rs`).
    skinning: skin::Skinning,
    /// Static mesh instances whose replaced payload holds the shape the
    /// last frame with motion drew, and the motion frame each new shape was
    /// written for (`apply.rs` `deformed_history`).
    deformed_settling: HashMap<render_model::RenderHandle, u64>,
    ghosts: HashMap<render_presentation::GhostPlateHandle, ghost::GhostPlate>,
    ghost_pipelines: ghost::GhostPipelines,
    /// Overlay sets and what inspection shows (`overlays.rs`).
    overlays: overlays::Overlays,
    /// Engine-owned cameras drawn beside the product's (`inspection.rs`).
    inspection_views: Vec<inspection::InspectionView>,
    /// The ones the last composition frame drew.
    drawn_inspection: Vec<inspection::InspectionView>,
    /// Counts applied deltas; offscreen composition targets re-render when
    /// it moves past the value they were drawn at.
    scene_generation: u64,
    /// Counts parts rig definitions (`parts_rigs.rs`).
    parts_rig_generation: u64,
    compose: compose::Compose,
    /// The picture the primary views draw into at render resolution while
    /// an upscale stage or an image effect runs, kept while its size and
    /// sample count hold.
    picture: Option<target::RenderPicture>,
    /// The render picture the world draws into while Ray Reconstruction runs
    /// (the output-size picture is `picture`), whether this frame takes it,
    /// and whether it ran.
    reconstruction_picture: Option<target::RenderPicture>,
    reconstructing: bool,
    reconstructed: bool,
    /// While a primary frame draws under a temporal stage, its picture's
    /// viewmodel depth, which the viewmodel passes draw against
    /// (`RenderPicture::viewmodel_depth`).
    viewmodel_depth: Option<wgpu::TextureView>,
    /// The last primary frame's resolutions and upscale stage, for the
    /// readout.
    upscaled: UpscaleReadout,
    /// The frame's output height, which a picture's scale is measured
    /// against (`picture_scale`).
    output_height: u32,
    /// The step from that picture to output resolution (`upscale.rs`).
    upscale: upscale::Upscale,
    /// The jitter, motion target and history a temporal stage reads
    /// (`motion.rs`).
    temporal: motion::Temporal,
    /// Whether the window the renderer last drew to can present only in step
    /// with its refresh (`WindowSurface::vsync_only`); `None` before a window
    /// frame.
    display_vsync_only: Option<bool>,
    /// CPU time this frame spent building draw lists (`batch`), reported as
    /// `FrameStats::cpu_batch_us`.
    batch_time: std::time::Duration,
    /// What scattered patches have cost to take in (`ScatterUploadReadout`).
    scatter_upload: ScatterUploadReadout,
    /// Every scatter run's copies (`scatter.rs`).
    scatter_copies: scatter::ScatterCopies,
    ambient_occlusion: ambient_occlusion::AmbientOcclusionPass,
    /// The world's HDR targets and the finish pass.
    finish: finish::Finish,
    distance_fields: distance_fields::DistanceFields,
    /// The world boxes of the resident distance fields, at the scene
    /// generation they were gathered at (`frame.rs` `gather_field_entries`).
    field_entries: Option<(u64, Vec<distance_fields::FieldEntry>)>,
    light_clusters: light_clusters::LightClusters,
    culling: culling::GpuCulling,
    /// Scatter runs selected copy by copy (`scatter_select.rs`): the
    /// world's, and the backdrop's.
    scatter_select: scatter_select::ScatterSelect,
    backdrop_select: scatter_select::ScatterSelect,
    /// Impostor levels' baked views (`impostor.rs`).
    impostors: impostor::Impostors,
    /// Selected scatter copies tested against the view's opaque depth
    /// (`occlusion.rs`).
    occlusion: occlusion::Occlusion,
    /// The meshes the selected scatter copies draw, pooled (`mesh_pool.rs`).
    mesh_pool: mesh_pool::MeshPool,
    /// Every static mesh, pooled so draw lists bind no mesh between batches
    /// (`mesh_pool.rs`); the static meshes defined since the last frame, to
    /// copy in; and whether one was released since.
    static_pool: mesh_pool::MeshPool,
    /// Each static mesh's place in the static pool, by its `names` id: its
    /// base vertex and first index there. None until the frame after its
    /// definition, and for a mesh the pool does not take.
    static_pool_places: Vec<Option<(u32, u32)>>,
    static_pool_pending: Vec<u32>,
    static_pool_released: bool,
    /// The frame's indirect arguments for runs of pooled batches
    /// (`draw_args.rs`); None where indirect draws cannot name their first
    /// instance.
    draw_args: Option<std::sync::Mutex<draw_args::DrawArgs>>,
    composition: composition::ViewComposition,
    effects: effects::Effects,
    splats: splats::Splats,
    /// Rain or snow around the camera (`precipitation.rs`).
    precipitation: precipitation::Precipitation,
    /// Projected decals over the opaque world (`decals.rs`).
    decals: decals::Decals,
    /// The volumetric fog over each world view (`volumetric_fog.rs`).
    volumetric_fog: volumetric_fog::VolumetricFog,
    /// The product's image effect over each primary view (`image_effect.rs`).
    image_effect: image_effect::ImageEffect,
    particles: particles::Particles,
    labels: labels::Labels,
    video: video::Video,
    /// The size of the window surface last presented, if any.
    surface_size: Option<(u32, u32)>,
    /// The scene's acceleration structures, while something asks for them
    /// (`ray_scene.rs`), and whether something does.
    ray_scene: Option<ray_scene::RayScene>,
    ray_scene_wanted: bool,
    /// What the world pipelines bind to trace the sun's shadows, while
    /// they do (`ray_shadows.rs`).
    ray_shadows: Option<ray_shadows::RayShadows>,
    /// Ray-traced global illumination, while it is selected and nothing
    /// refuses it, and the tools' asking for it without its denoiser.
    ray_gi: Option<ray_gi::RayGi>,
    ray_gi_without_denoiser: bool,
    /// Toward the sun whose shadows rays trace, while they do.
    ray_sun_toward: Option<glam::Vec3>,
    /// Deferred textures and meshes being decoded and uploaded on workers,
    /// and product shader variants being made there (`prepare.rs`).
    preparation: prepare::Preparation,
    /// Nodes drawing nothing until a product shader variant one of their
    /// parts draws with is taken in (`variants.rs`).
    waiting_for_variants: std::collections::BTreeSet<render_model::RenderHandle>,
    /// Materials defined again while a texture they sample or their
    /// variant is being prepared: each draws as it was defined until then
    /// (`Renderer::insert_material`).
    redefining: std::collections::BTreeMap<u32, render_model::RenderMaterialDescriptor>,
    /// What a material defined again waits for: its own textures and
    /// variant being prepared, and what its users' new parts wait for (a
    /// part variant of their own, a texture another of their materials
    /// samples) while they keep the parts that drew, which would draw the
    /// new definition with their old shader (`Renderer::place_material`).
    /// A take-in defines it again once none of these is still prepared
    /// (`Renderer::redefine_ready_materials`). A user's other material
    /// placed meanwhile (not one put back to wait) drops the entry, so
    /// the call's end, or the pass placing it, looks again at what its
    /// users wait for now.
    redefining_waits: std::collections::BTreeMap<u32, Vec<String>>,
    /// What the parts of users kept as they were wait for, while a
    /// material's users are rebuilt with it (`Renderer::rebuild_node`).
    kept_waits: Option<Vec<String>>,
    /// How many material bind groups were made (`material_bind_group`).
    #[cfg(test)]
    materials_realized: std::cell::Cell<u32>,
    /// The entities whose drawing nodes the frame being applied has
    /// destroyed (`NodeRow::succeeds_drawn`), with a static mesh instance's
    /// parts and its `names`, which the entity's next node draws while its
    /// own wait; the call's end removes those no node took.
    replaced: HashMap<u64, (Vec<tables::PartId>, Vec<u32>)>,
    /// Nodes drawing the parts they kept while their own wait
    /// (`Renderer::rebuild_node`).
    holding: std::collections::BTreeSet<render_model::RenderHandle>,
    /// Releases of meshes and materials those parts draw with, put off
    /// until none does (`Renderer::put_off_release`).
    releasing: Vec<apply::Release>,
    /// Material features whose product shader did not compose, and why:
    /// those materials draw with the standard shade stage.
    failed_variants: HashMap<shaders::Features, String>,
}

/// The screen reflection's march at low and high quality: its steps and its
/// reach in metres.
const SCREEN_REFLECTION_MARCH: [(u32, f32); 2] = [(16, 24.0), (40, 48.0)];

/// Initial storage sizes; both grow by doubling.
const INITIAL_PARTS_BYTES: u64 = 64 * 1024;
const INITIAL_LIGHTS_BYTES: u64 = 4 * 1024;
const INITIAL_INSTANCES_BYTES: u64 = 16 * 1024;

/// A splat card level bias as the renderer draws it: within
/// `RendererSettingsDescriptor::SPLAT_CARD_LEVEL_BIAS`, the default for one
/// not finite.
fn drawn_card_level_bias(bias: f32) -> f32 {
    let range = RendererSettingsDescriptor::SPLAT_CARD_LEVEL_BIAS;
    if bias.is_finite() {
        bias.clamp(*range.start(), *range.end())
    } else {
        RendererSettingsDescriptor::DEFAULT.splat_card_level_bias
    }
}

impl Renderer {
    pub fn new(gpu: &Gpu, options: RendererOptions) -> Self {
        let options = RendererOptions {
            splat_card_level_bias: drawn_card_level_bias(options.splat_card_level_bias),
            ..options
        };
        let gpu = &gpu.for_renderer();
        let device = &gpu.device;
        let mut layouts = Layouts::new(
            device,
            gpu.reflect_refusal().is_none(),
            ray_scene::refusal(gpu).is_none(),
        );
        let frame_buffer = frame::frame_uniform_buffer(device);
        let cloud_regions_buffer = frame::storage_buffer(
            device,
            "render-wgpu cloud regions",
            frame::CLOUD_REGION_BYTES * render_model::CloudRegionDescriptor::MAX_REGIONS as u64,
        );
        let parts_buffer = frame::storage_buffer(device, "render-wgpu parts", INITIAL_PARTS_BYTES);
        let lights_buffer =
            frame::storage_buffer(device, "render-wgpu lights", INITIAL_LIGHTS_BYTES);
        let instances_buffer =
            frame::storage_buffer(device, "render-wgpu instances", INITIAL_INSTANCES_BYTES);
        let shadows = shadows::ShadowMaps::new(device, &layouts.shadow_layer);
        let sky_light = sky_light::SkyLight::new(gpu);
        let shadow_timer = timing::PassTimer::new(gpu, "shadows");
        let backdrop_shadow_timer = timing::PassTimer::new(gpu, "backdrop-shadows");
        let probes = probes::ProbeVolume::new(gpu);
        let scatter_copies = scatter::ScatterCopies::new(gpu);
        let light_clusters = light_clusters::LightClusters::new(
            gpu,
            pipelines::standard(layouts.shaders.module(
                device,
                Entry::LightClusters,
                Features::default(),
            )),
        );
        let culling = culling::GpuCulling::new(
            gpu,
            pipelines::standard(
                layouts
                    .shaders
                    .module(device, Entry::Cull, Features::default()),
            ),
        );
        let mut selection = |layer| {
            scatter_select::ScatterSelect::new(
                gpu,
                pipelines::standard(layouts.shaders.module(
                    device,
                    Entry::ScatterSelect,
                    Features::default(),
                )),
                layer,
            )
        };
        let scatter_select = selection(frame::ViewLayer::World);
        let backdrop_select = selection(frame::ViewLayer::Backdrop);
        let occlusion = occlusion::Occlusion::new(
            gpu,
            pipelines::standard(
                layouts
                    .shaders
                    .module(device, Entry::Hiz, Features::default()),
            ),
        );
        let temporal = motion::Temporal::new(gpu);
        let frame_bind_group = frame::frame_bind_group(
            device,
            &layouts.frame,
            frame::FrameBindings {
                frame: &frame_buffer,
                parts: &parts_buffer,
                lights: &lights_buffer,
                instances: &instances_buffer,
                shadows: &shadows,
                sky_light: &sky_light,
                clusters: &light_clusters.clusters,
                probes: &probes,
                cloud_regions: &cloud_regions_buffer,
                copies: scatter_copies.buffer(),
                temporal: &temporal,
            },
        );
        let caster_bind_group = frame::caster_bind_group(
            device,
            &layouts.casters,
            &frame_buffer,
            &parts_buffer,
            &instances_buffer,
            &shadows,
            scatter_copies.buffer(),
        );
        let white = white_texture(gpu);
        let decals = decals::Decals::new(gpu, &layouts.decals, &white);
        let layer_builder = layers::LayerBuilder::new(device, &gpu.queue);
        let (unlit_material, lit_fallback_material) =
            apply::builtin_materials(device, &layouts.material, &white, &layer_builder.defaults);
        let finish = finish::Finish::new(gpu, &mut layouts.shaders);
        let water = water::WaterScene::new(gpu, &mut layouts.shaders);
        let effects = effects::Effects::new(
            gpu,
            &layouts.frame,
            pipelines::standard(layouts.shaders.module(
                device,
                Entry::Effects,
                Features::default(),
            )),
        );
        let skinning = skin::Skinning::new(gpu, || {
            pipelines::standard(
                layouts
                    .shaders
                    .module(device, Entry::Skin, Features::default()),
            )
        });
        let splats = splats::Splats::new(
            gpu,
            pipelines::standard(
                layouts
                    .shaders
                    .module(device, Entry::Splats, Features::default()),
            ),
            pipelines::standard(layouts.shaders.module(
                device,
                Entry::SplatLight,
                Features::default(),
            )),
            pipelines::standard(layouts.shaders.module(
                device,
                Entry::SplatCards,
                Features::default(),
            )),
            pipelines::standard(layouts.shaders.module(
                device,
                Entry::SplatBase,
                Features::default(),
            )),
            &layouts.frame,
        );
        let volumetric_fog = volumetric_fog::VolumetricFog::new(
            gpu,
            pipelines::standard(layouts.shaders.module(
                device,
                Entry::VolumetricFog,
                Features::default(),
            )),
            pipelines::standard(layouts.shaders.module(
                device,
                Entry::FogRegion,
                Features::default(),
            )),
            &layouts.frame,
        );
        let precipitation = precipitation::Precipitation::new(
            device,
            &mut layouts.shaders,
            &layouts.frame,
            effects.scene_depth_layouts(),
        );
        let ghost_shader = pipelines::standard(layouts.shaders.module(
            device,
            Entry::Ghost,
            Features::default(),
        ));
        let compose_shader = pipelines::standard(layouts.shaders.module(
            device,
            Entry::Compose,
            Features::default(),
        ));
        let ambient_occlusion_shader = pipelines::standard(layouts.shaders.module(
            device,
            Entry::AmbientOcclusion,
            Features::default(),
        ));
        let ambient_occlusion = ambient_occlusion::AmbientOcclusionPass::new(
            gpu,
            ambient_occlusion_shader,
            &layouts.ambient_occlusion,
        );
        let distance_fields = distance_fields::DistanceFields::new(
            gpu,
            pipelines::standard(layouts.shaders.module(
                device,
                Entry::DistanceField,
                Features::default(),
            )),
        );
        let mut renderer = Self {
            gpu: gpu.clone(),
            product_settings: options.settings(),
            player_settings: RendererSettingsOverrides::default(),
            options,
            pending_options: None,
            names_targets: false,
            traced_waits: false,
            layouts,
            pipelines: Vec::new(),
            tables: Tables::new(),
            white,
            layer_builder,
            builtins: HashMap::new(),
            unlit_material,
            lit_fallback_material,
            frame_buffer,
            cloud_regions_buffer,
            parts_buffer,
            lights_buffer,
            lights: Default::default(),
            sun: None,
            sky_clouds: Default::default(),
            glow_kept: false,
            sky_light,
            probes,
            global_lights: 0,
            instances_buffer,
            casters_uploaded: false,
            views: Default::default(),
            backdrop: None,
            cloud_march: cloud_march::CloudMarch::new(gpu),
            star_field: stars::StarField::new(gpu),
            shadows,
            shadow_candidates: Vec::new(),
            casting: Default::default(),
            shadow_eye: glam::Vec3::ZERO,
            shadows_chosen: false,
            shadows_limited: false,
            shadows_rendered: (0, 0),
            sky_captured: false,
            shadow_timer,
            backdrop_shadow_timer,
            exposure_adapted: false,
            reading: false,
            frame_bind_group,
            caster_bind_group,
            sky_bind_group: None,
            sky_panorama: false,
            moon_bind_groups: Default::default(),
            water,
            surface_size: None,
            ray_scene: None,
            ray_scene_wanted: false,
            ray_gi: None,
            ray_gi_without_denoiser: false,
            ray_shadows: None,
            ray_sun_toward: None,
            preparation: prepare::Preparation::default(),
            waiting_for_variants: std::collections::BTreeSet::new(),
            redefining: std::collections::BTreeMap::new(),
            redefining_waits: std::collections::BTreeMap::new(),
            kept_waits: None,
            #[cfg(test)]
            materials_realized: Default::default(),
            replaced: HashMap::new(),
            holding: std::collections::BTreeSet::new(),
            releasing: Vec::new(),
            failed_variants: HashMap::new(),
            animation_time: 0.0,
            presentation_time: 0.0,
            animation_facts: Vec::new(),
            animation_generations: HashMap::new(),
            skinned_settling: Vec::new(),
            skinning,
            deformed_settling: HashMap::new(),
            ghosts: HashMap::new(),
            ghost_pipelines: ghost::GhostPipelines::new(device, ghost_shader),
            overlays: overlays::Overlays::new(),
            inspection_views: Vec::new(),
            drawn_inspection: Vec::new(),
            scene_generation: 0,
            parts_rig_generation: 0,
            compose: compose::Compose::new(device, compose_shader),
            picture: None,
            reconstruction_picture: None,
            reconstructing: false,
            reconstructed: false,
            viewmodel_depth: None,
            upscaled: UpscaleReadout::default(),
            output_height: 1,
            upscale: upscale::Upscale::new(gpu),
            temporal,
            display_vsync_only: None,
            batch_time: std::time::Duration::ZERO,
            scatter_upload: ScatterUploadReadout::default(),
            scatter_copies,
            ambient_occlusion,
            finish,
            distance_fields,
            field_entries: None,
            light_clusters,
            culling,
            scatter_select,
            backdrop_select,
            impostors: impostor::Impostors::new(device),
            occlusion,
            mesh_pool: mesh_pool::MeshPool::new(gpu, "scatter"),
            static_pool: mesh_pool::MeshPool::new(gpu, "static"),
            static_pool_places: Vec::new(),
            static_pool_pending: Vec::new(),
            static_pool_released: false,
            draw_args: draw_args::DrawArgs::new(gpu).map(std::sync::Mutex::new),
            composition: Default::default(),
            effects,
            splats,
            precipitation,
            decals,
            volumetric_fog,
            image_effect: image_effect::ImageEffect::new(gpu),
            particles: Default::default(),
            labels: labels::Labels::new(gpu.max_texture_dimension()),
            video: video::Video::new(device),
        };
        for kind in [
            Builtin::Cube,
            Builtin::Sphere,
            Builtin::Quad,
            Builtin::Point,
        ] {
            let geometry = primitives::builtin(kind);
            let count = geometry.indices.len() as u32;
            let mesh = renderer
                .upload_vertices(
                    "render-wgpu builtin",
                    &geometry.vertices,
                    &geometry.indices,
                    tables::Topology::Triangles,
                    vec![(0, 0, count)],
                    Default::default(),
                )
                .expect("a device has room for the builtin meshes");
            renderer.builtins.insert(kind, mesh);
        }
        renderer.tables.parts.selecting = renderer.scatter_select.available();
        if renderer.options.dlss {
            renderer.upscale.prepare_dlss(&renderer.gpu);
        }
        renderer
    }

    pub fn options(&self) -> RendererOptions {
        self.options
    }

    /// Target pixels per CSS pixel of the output: the desktop window's scale
    /// factor, or the stream viewer's device pixel ratio. The host sets it,
    /// not the product. Labels, pixel-sized sprites and particle points are
    /// authored in CSS pixels and keep that size on a denser target. Labels rasterize again at a new ratio.
    pub fn set_pixel_ratio(&mut self, ratio: f32) {
        if ratio.is_finite() && ratio > 0.0 {
            self.labels.set_pixel_ratio(ratio);
        }
    }

    pub fn pixel_ratio(&self) -> f32 {
        self.labels.pixel_ratio()
    }

    /// Change host options; lights (and shadow layers) are re-derived on the
    /// next render. Retained chunk fields take or give up their atlas bricks
    /// as the occlusion path enters or leaves the distance-field path.
    /// Replace the options. Their settings are the product's: the player's
    /// choices (`set_player_settings`) still apply over them.
    pub fn set_options(&mut self, options: RendererOptions) {
        self.product_settings = options.settings();
        let layered = options.with_settings(&self.player_settings.apply(self.product_settings));
        self.realize_options(layered);
    }

    /// The player's choices: the video options', and a window mode the
    /// window showed by itself (`adopt_window_mode`).
    pub fn player_settings(&self) -> RendererSettingsOverrides {
        self.player_settings
    }

    /// The player's choices (video options), applied over every product
    /// request from now on, and over the current one at once.
    pub fn set_player_settings(&mut self, player: RendererSettingsOverrides) {
        self.player_settings = player;
        self.set_options(self.options.with_settings(&self.product_settings));
    }

    /// On an output that names its targets and draws a level, options that
    /// draw into a target or cast with pipelines not made yet (4x to
    /// temporal, shadows on, a sky light's capture) wait while the workers
    /// make them: the picture keeps the options it has, the readout shows
    /// them asked for, and a later committed call takes them in
    /// (`advance_options`). Newer options replace waiting ones. Everything
    /// else, and a renderer that only reads, takes them at once.
    fn realize_options(&mut self, options: RendererOptions) {
        if self.names_targets && self.draws_parts() && !self.prepare_options(options) {
            self.pending_options = Some(options);
            return;
        }
        self.pending_options = None;
        self.apply_options(options);
    }

    /// Name the targets `options` draw into beside those named, and ask the
    /// workers for what they lack. Whether nothing is lacking.
    fn prepare_options(&mut self, options: RendererOptions) -> bool {
        if options.dlss {
            self.upscale.prepare_dlss(&self.gpu);
        }
        // Named and asked for as under them: `request_variant` reads their
        // shadows.
        let drawn = std::mem::replace(&mut self.options, options);
        let named = self.world_targets();
        self.name_targets(named);
        let ready = self.fill_named_targets();
        self.options = drawn;
        ready
    }

    /// Take waiting options in once what they draw with is: at the start of
    /// a committed call (`install_prepared`).
    pub(crate) fn advance_options(&mut self) {
        if let Some(pending) = self.pending_options {
            if self.prepare_options(pending) {
                self.pending_options = None;
                self.apply_options(pending);
            }
        }
    }

    fn apply_options(&mut self, options: RendererOptions) {
        let traced = |options: &RendererOptions| {
            options.ambient_occlusion.path == AmbientOcclusionPath::DistanceField
        };
        let (was, now) = (traced(&self.options), traced(&options));
        if options.dlss {
            self.upscale.prepare_dlss(&self.gpu);
        }
        let reskin = options.cpu_skinning != self.options.cpu_skinning;
        self.options = options;
        if reskin {
            self.reset_animated_instances();
        }
        self.tables.lights_dirty = true;
        if was != now {
            self.field_entries = None;
            for mesh in self.tables.payload_meshes.values_mut() {
                let Some(field) = &mut mesh.distance_field else {
                    continue;
                };
                if now {
                    field.slot = field
                        .slot
                        .or_else(|| self.distance_fields.allocate(&self.gpu, &field.data));
                } else if let Some(slot) = field.slot.take() {
                    self.distance_fields.release(slot);
                }
            }
        }
    }

    /// Realize a product's settings (`EnvironmentOp::SetRendererSettings`).
    pub(crate) fn set_settings(&mut self, settings: &RendererSettingsDescriptor) {
        self.set_options(self.options.with_settings(settings));
    }

    /// Samples per pixel the primary destination should have: the option,
    /// or 4 where this device cannot multisample at it. Hosts size their
    /// targets by it.
    pub fn samples(&self) -> u32 {
        if self.gpu.samples_supported(self.options.samples) {
            self.options.samples
        } else {
            RendererSettingsDescriptor::DEFAULT.antialiasing.samples()
        }
    }

    /// Name the targets an output's world passes will draw into, while
    /// none has drawn: the workers then make a level's pipelines on them
    /// before its first frame (`variants.rs`), and the frame makes none.
    /// What draws an output calls this around each call it applies
    /// (`SceneDriver`), so a setting the call changes names its targets
    /// before the call's parts are taken in; a renderer that only reads (a
    /// capture's, a ghost plate's) names none, and its targets make theirs
    /// as they first draw. A target named after its layers' variants are
    /// known (a world sun published after the level) is filled by the
    /// workers (`fill_named_targets`); options that would draw into one wait
    /// for it (`realize_options`).
    ///
    /// They follow from the settings as a frame's do (`draw_primary`,
    /// `draw_primary_view`, `encode_view`): the picture's samples, motion
    /// and guides under the stage selected; the world's traced sun shadows
    /// while a world sun casts, and its rays' light where they denoise; the
    /// viewmodel without either, and without motion under Ray
    /// Reconstruction; the backdrop's passes without motion; and the sky
    /// light's one-sample capture of the backdrop while that light is on. A
    /// target an overlay's guides or a reading add is not named.
    pub(crate) fn name_world_targets(&mut self) {
        self.names_targets = true;
        let named = self.world_targets();
        if self.name_targets(named) {
            self.fill_named_targets();
        }
    }

    /// The targets the options in effect draw into, and the layers that
    /// draw into each (`name_world_targets`).
    fn world_targets(&self) -> Vec<(target::ColorTarget, u8)> {
        let stage = UpscaleMethod::selected(
            &self.options,
            self.temporal_refusal().is_none(),
            self.dlss_refusal().is_none(),
        );
        let temporal = stage.is_some_and(UpscaleMethod::temporal);
        let lit = self.ray_gi_wanted();
        let reconstruct = stage == Some(UpscaleMethod::Dlss)
            && lit
            && self.one_whole_view()
            && self.upscale.ray_reconstruction_refusal().is_none();
        let guides = (reconstruct || lit && self.ray_gi_without_denoiser)
            && self.gpu.guides_refusal().is_none();
        let motion = temporal || guides;
        // A temporal stage's picture is single-sample.
        let samples = if temporal { 1 } else { self.samples() };
        let screen_reflections =
            self.screen_reflection_march().is_some() && self.layouts.reflect.is_some();
        let plain = |samples| target::ColorTarget {
            screen_reflections,
            ..target::ColorTarget::new(finish::HDR_FORMAT, samples)
        };
        let picture = target::ColorTarget {
            motion,
            guides,
            ..plain(samples)
        };
        let world = target::ColorTarget {
            ray_shadows: self.ray_shadows_drawn() && self.world_sun_casts(),
            ray_gi: lit && samples == 1 && (reconstruct || self.ray_gi_without_denoiser),
            ..picture
        };
        let viewmodel = if reconstruct { plain(1) } else { picture };
        let backdrop = plain(samples);
        let mut named = vec![
            (world, frame::ViewLayer::World.bit()),
            (viewmodel, frame::ViewLayer::Viewmodel.bit()),
            (backdrop, frame::ViewLayer::Backdrop.bit()),
        ];
        if self
            .tables
            .environment
            .sky_light
            .is_some_and(|sky_light| sky_light.intensity > 0.0)
        {
            named.push((self.sky_capture_target(), frame::ViewLayer::Backdrop.bit()));
        }
        named
    }

    /// The target the sky light's capture draws the backdrop into.
    fn sky_capture_target(&self) -> target::ColorTarget {
        target::ColorTarget {
            screen_reflections: self.screen_reflection_march().is_some()
                && self.layouts.reflect.is_some(),
            ..target::ColorTarget::new(finish::HDR_FORMAT, 1)
        }
    }

    /// Whether the sky light's capture may draw: on an output that names its
    /// targets, once the workers have filled its target with the backdrop's
    /// variants (sky light turned on as a level draws). Until then the
    /// capture waits, and the light is as it was.
    pub(crate) fn sky_capture_ready(&self) -> bool {
        let backdrop = frame::ViewLayer::Backdrop;
        let key = self.sky_capture_target();
        !self.names_targets
            || self
                .pipelines
                .iter()
                .find(|set| set.target == key)
                .is_some_and(|set| !self.layouts.lacks(set, backdrop))
    }

    /// Hold pipelines for each target and the layers drawing into it.
    /// Whether a layer now draws into a target that holds none of its
    /// parts' variants yet, though they are known: a world sun published
    /// after the level, a setting changed as the game runs.
    fn name_targets(&mut self, named: Vec<(target::ColorTarget, u8)>) -> bool {
        let mut added = 0;
        for (key, layers) in named {
            let index = match self.pipelines.iter().position(|set| set.target == key) {
                Some(index) => index,
                None => {
                    self.pipelines
                        .push(self.layouts.pipelines(&self.gpu.device, key));
                    self.pipelines.len() - 1
                }
            };
            added |= layers & !self.pipelines[index].layers;
            self.pipelines[index].layers |= layers;
        }
        self.layouts
            .variants
            .known
            .values()
            .any(|noted| noted & added != 0)
    }

    /// Ask the workers for every known variant the named targets lack, and
    /// its casters where shadows draw (`Layouts::variant_work`), each
    /// layer's together. Whether none is lacking.
    fn fill_named_targets(&mut self) -> bool {
        let mut wanted: Vec<(shaders::Features, frame::ViewLayer, Vec<batch::Pass>, bool)> =
            Vec::new();
        for (&(features, pass), &noted) in &self.layouts.variants.known {
            for layer in frame::ViewLayer::ALL {
                if noted & layer.bit() == 0 {
                    continue;
                }
                let casts = noted & pipelines::Variants::CASTS != 0;
                match wanted
                    .iter_mut()
                    .find(|(known, on, ..)| *known == features && *on == layer)
                {
                    Some((.., passes, cast)) => {
                        passes.push(pass);
                        *cast |= casts;
                    }
                    None => wanted.push((features, layer, vec![pass], casts)),
                }
            }
        }
        let mut ready = true;
        for (features, layer, passes, casts) in wanted {
            ready &= self.request_variant(
                features,
                &passes,
                variants::Wanted::Part(Some(layer)),
                casts,
            );
        }
        ready
    }

    /// Whether the world's traced target, where its sun's shadows are traced,
    /// holds every variant the world's parts draw: one named after they were
    /// known is filled by the workers (`name_targets`), and the sun's
    /// shadows draw as cascades until it is. A renderer that only reads
    /// makes them as it first draws there.
    pub(crate) fn traced_world_ready(&mut self) -> bool {
        let world = frame::ViewLayer::World;
        let ready = !self.names_targets
            || self.world_targets().into_iter().all(|(key, layers)| {
                !key.ray_shadows
                    || layers & world.bit() == 0
                    || self
                        .pipelines
                        .iter()
                        .find(|set| set.target == key)
                        .is_some_and(|set| !self.layouts.lacks(set, world))
            });
        self.traced_waits = !ready;
        ready
    }

    /// Why frames draw without the temporal upscale stage: a software
    /// adapter refuses it (a GPU-only feature,
    /// docs/verification.md#gpu-verification). They then draw without
    /// anti-aliasing, at the render scale through the bilinear stage or a
    /// product image effect.
    pub(crate) fn temporal_refusal(&self) -> Option<SettingRefusal> {
        self.gpu
            .is_software()
            .then_some(SettingRefusal::SoftwareAdapter)
    }

    /// Draw global illumination under any temporal stage, noise and all,
    /// though no Ray Reconstruction runs: for tools and tests on GPUs
    /// without it.
    #[doc(hidden)]
    pub fn set_ray_gi_without_denoiser(&mut self, wanted: bool) {
        self.ray_gi_without_denoiser = wanted;
    }

    /// Why DLSS does not draw the temporal stage, if it cannot
    /// (`dlss.rs`): TAAU draws in its place.
    pub(crate) fn dlss_refusal(&self) -> Option<DlssRefusal> {
        self.upscale.dlss_refusal()
    }

    /// Whether window output should wait for the display's refresh.
    pub fn vsync(&self) -> bool {
        self.options.vsync
    }

    /// How the desktop window should show.
    pub fn window_mode(&self) -> render_model::WindowMode {
        self.options.window_mode
    }

    /// The window shows `mode` other than by the request: it reopened in
    /// the player's remembered mode, the player changed it through the
    /// window manager, or it shows the player's video option. A mode the
    /// window shows is the player's, never the product's: it becomes the
    /// player's window-mode choice where it differs from the request, and
    /// the product's request stays as the product set it ("Game default"
    /// returns to it).
    pub fn adopt_window_mode(&mut self, mode: render_model::WindowMode) {
        if self
            .player_settings
            .apply(self.product_settings)
            .window_mode
            != mode
        {
            self.player_settings.window_mode = Some(mode);
        }
        self.options.window_mode = mode;
        if let Some(waiting) = &mut self.pending_options {
            waiting.window_mode = mode;
        }
    }

    /// The present modes of the display the renderer draws to, from which
    /// the readout judges whether a request for no vsync is realized
    /// (`WindowSurface::vsync_only_among`). The window paths note their
    /// surface's every frame; a host presenting another way notes its own.
    pub fn set_display_present_modes(&mut self, modes: &[wgpu::PresentMode]) {
        self.display_vsync_only = Some(WindowSurface::vsync_only_among(modes));
    }

    /// The settings in effect and what the device refused.
    pub fn settings_readout(&self) -> RendererSettingsReadout {
        let requested = self.options.settings();
        let mut effective = requested;
        let antialiasing = if self.options.temporal {
            self.temporal_refusal()
                .inspect(|_| {
                    effective.antialiasing = Antialiasing::Off;
                })
                .or_else(|| {
                    self.options
                        .dlss
                        .then(|| self.dlss_refusal())
                        .flatten()
                        .map(|refused| {
                            effective.antialiasing = Antialiasing::Temporal;
                            refused.refusal
                        })
                })
        } else {
            (!self.gpu.samples_supported(self.options.samples)).then(|| {
                effective.antialiasing =
                    Antialiasing::from_samples(self.samples()).unwrap_or_default();
                SettingRefusal::UnsupportedSampleCount
            })
        };
        let ambient_occlusion = match requested.ambient_occlusion.mode {
            AmbientOcclusionMode::DistanceField if !self.distance_fields.available() => {
                Some(SettingRefusal::NoComputeShaders)
            }
            AmbientOcclusionMode::RayTraced => {
                ray_scene::refusal(&self.gpu).map(|(refusal, _)| refusal)
            }
            _ => None,
        };
        if ambient_occlusion.is_some() {
            effective.ambient_occlusion.mode = AmbientOcclusionMode::ScreenSpace;
        }
        let clustered_lighting = (requested.clustered_lighting
            && self.light_clusters.readout().refused.is_some())
        .then(|| {
            effective.clustered_lighting = false;
            SettingRefusal::NoComputeShaders
        });
        let gpu_culling = (requested.gpu_culling && !self.culling.available()).then(|| {
            effective.gpu_culling = false;
            SettingRefusal::NoIndirectDraws
        });
        let occlusion_culling = (requested.occlusion_culling
            && !(self.occlusion.available()
                && (self.culling.available() || self.scatter_select.available())))
        .then(|| {
            effective.occlusion_culling = false;
            if self.occlusion.available() {
                SettingRefusal::NoIndirectDraws
            } else {
                SettingRefusal::NoComputeShaders
            }
        });
        let vsync = (!requested.vsync && self.display_vsync_only == Some(true)).then(|| {
            effective.vsync = true;
            SettingRefusal::VsyncOnly
        });
        let volumetric_fog = (requested.volumetric_fog != render_model::VolumetricFogQuality::Off
            && self.volumetric_fog.refused().is_some())
        .then(|| {
            effective.volumetric_fog = render_model::VolumetricFogQuality::Off;
            if self.gpu.is_software() {
                SettingRefusal::SoftwareAdapter
            } else {
                SettingRefusal::NoComputeShaders
            }
        });
        let volumetric_clouds = (requested.volumetric_clouds
            != render_model::VolumetricCloudsQuality::Off
            && self.gpu.is_software())
        .then(|| {
            effective.volumetric_clouds = render_model::VolumetricCloudsQuality::Off;
            SettingRefusal::SoftwareAdapter
        });
        let screen_reflections = (requested.screen_reflections
            != render_model::ScreenReflectionsQuality::Off)
            .then(|| self.screen_reflections_refusal())
            .flatten()
            .inspect(|_| {
                effective.screen_reflections = render_model::ScreenReflectionsQuality::Off;
            });
        let ray_traced_shadows = requested
            .ray_traced_shadows
            .then(|| ray_scene::refusal(&self.gpu))
            .flatten()
            .map(|(refusal, _)| {
                effective.ray_traced_shadows = false;
                refusal
            });
        let global_illumination = (requested.global_illumination
            != render_model::GlobalIllumination::Off)
            .then(|| self.ray_gi_refusal())
            .flatten()
            .inspect(|_| {
                effective.global_illumination = render_model::GlobalIllumination::Off;
            });
        RendererSettingsReadout {
            // Options waiting for their pipelines are asked for; those
            // drawing are in effect (`realize_options`).
            requested: self
                .pending_options
                .map_or(requested, |pending| pending.settings()),
            product: self.product_settings,
            player: self.player_settings,
            effective,
            ambient_occlusion,
            antialiasing,
            vsync,
            clustered_lighting,
            gpu_culling,
            occlusion_culling,
            volumetric_fog,
            volumetric_clouds,
            screen_reflections,
            ray_traced_shadows,
            global_illumination,
            anisotropic_filtering: self
                .gpu
                .is_software()
                .then_some(SettingRefusal::SoftwareAdapter),
            fog_field_readback: self.gpu.readback_refusal(),
            ray_queries_after_restart: ray_scene::after_restart(&self.gpu),
        }
    }

    /// Whether ambient occlusion draws as rays (`ray_shadows.rs`): asked
    /// for, on a device that traces rays.
    pub(crate) fn ray_occlusion_drawn(&self) -> bool {
        self.options.ambient_occlusion.path == AmbientOcclusionPath::RayTraced
            && self.options.ambient_occlusion.strength > 0.0
            && ray_scene::refusal(&self.gpu).is_none()
    }

    /// Whether the sun's shadows draw as rays (`ray_scene.rs`): asked for,
    /// with shadows on, on a device that traces rays.
    pub(crate) fn ray_shadows_drawn(&self) -> bool {
        self.options.ray_traced_shadows
            && self.options.shadows
            && ray_scene::refusal(&self.gpu).is_none()
    }

    /// Why water and reflecting materials cannot reflect the view on this
    /// device, if they cannot: a software adapter, or a device that binds
    /// too few textures for a reflecting material's pass
    /// (`Gpu::reflect_refusal`). Water still absorbs and refracts.
    fn screen_reflections_refusal(&self) -> Option<SettingRefusal> {
        if self.gpu.is_software() {
            Some(SettingRefusal::SoftwareAdapter)
        } else if self.layouts.reflect.is_none() {
            Some(SettingRefusal::TooFewTextureBindings)
        } else {
            None
        }
    }

    /// The screen reflection's march, steps and reach in metres, as it
    /// draws: none when off or refused.
    pub(crate) fn screen_reflection_march(&self) -> Option<(u32, f32)> {
        match self.options.screen_reflections {
            render_model::ScreenReflectionsQuality::Off => None,
            _ if self.screen_reflections_refusal().is_some() => None,
            render_model::ScreenReflectionsQuality::Low => Some(SCREEN_REFLECTION_MARCH[0]),
            render_model::ScreenReflectionsQuality::High => Some(SCREEN_REFLECTION_MARCH[1]),
        }
    }

    /// What the scatter patches made so far cost to take in.
    pub fn scatter_upload_readout(&self) -> ScatterUploadReadout {
        self.scatter_upload
    }

    /// The renderer's GPU passes (ambient occlusion's, then the world, its
    /// bloom and exposure, and its finish): each timed pass's cost, the
    /// adapter's compute limits, and the ambient occlusion the last world
    /// view took.
    pub fn gpu_readout(&self) -> GpuReadout {
        GpuReadout {
            timestamps: self
                .gpu
                .device
                .features()
                .contains(wgpu::Features::TIMESTAMP_QUERY),
            limits: self.gpu.compute_limits(),
            passes: self
                .ambient_occlusion
                .timings()
                .into_iter()
                .chain(self.finish.timings())
                .chain([
                    self.shadow_timer
                        .as_ref()
                        .map_or_else(|| timing::untimed("shadows"), timing::PassTimer::readout),
                    self.backdrop_shadow_timer.as_ref().map_or_else(
                        || timing::untimed("backdrop-shadows"),
                        timing::PassTimer::readout,
                    ),
                    self.light_clusters.timing(),
                ])
                .chain(self.volumetric_fog.timings())
                .chain([self.culling.timing(), self.culling.selection_timing()])
                .chain(self.occlusion.timings())
                .chain([
                    self.scatter_select.timing(),
                    self.backdrop_select.timing(),
                    self.sky_light.timing(),
                    self.image_effect.timing(),
                    self.upscale.timing(),
                    self.upscale.reconstruction_timing(),
                    self.water.timing(),
                    self.effects.grid_timing(),
                    self.splats.timing(),
                    self.splats.occlusion_timing(),
                    self.skinning.timing(),
                ])
                .chain(
                    self.ray_scene
                        .as_ref()
                        .map(ray_scene::RayScene::timings)
                        .into_iter()
                        .flatten(),
                )
                .chain(
                    self.ray_shadows
                        .as_ref()
                        .map(ray_shadows::RayShadows::timing),
                )
                .chain(
                    self.ray_gi
                        .as_ref()
                        .map(ray_gi::RayGi::timings)
                        .into_iter()
                        .flatten(),
                )
                .collect(),
            ambient_occlusion: self.ambient_occlusion.readout(),
            distance_fields: self.distance_fields.readout(),
            light_clusters: self.light_clusters.readout(),
            gpu_culling: self.culling.readout(),
            scatter_selection: self.scatter_select.readout(self.scatter_copies.refused),
            backdrop_scatter_selection: self.backdrop_select.readout(0),
            impostors: self.impostors.readout(),
            occlusion: self.occlusion.readout(),
            indirect_light: self.probes.readout(),
            volumetric_fog: self.volumetric_fog.readout(),
            backdrop: self.backdrop,
            wetness: self.tables.environment.wetness,
            snow: self.tables.environment.snow,
            decals: self.decals.readout(),
            parts_rig_grid: self.effects.grid_readout(),
            splats: self.splats.readout(),
            upscale: self.upscaled,
            dlss: self.options.dlss.then(|| self.dlss_refusal()).flatten(),
            ray_reconstruction: (self.options.global_illumination
                != render_model::GlobalIllumination::Off)
                .then(|| self.upscale.ray_reconstruction_refusal())
                .flatten(),
            ray_gi: self.ray_gi.as_ref().map(ray_gi::RayGi::readout),
            device_lost: self.gpu.lost(),
            ray_scene: self.ray_scene_readout(),
            guides_refused: self
                .overlays
                .shown
                .guide
                .and_then(|_| self.gpu.guides_refusal()),
        }
    }

    /// The image effect's shader modules composed and pipelines made so
    /// far: a parameter change builds neither.
    pub fn image_effect_builds(&self) -> (u64, u64) {
        self.image_effect.builds()
    }

    /// The volumetric fog's medium, as `EnvironmentOp::SetVolumetricFog` sets
    /// it.
    pub fn set_volumetric_fog(&mut self, fog: render_model::VolumetricFogDescriptor) {
        self.tables.environment.volumetric_fog = fog;
    }

    /// Whether the sky's clouds draw raymarched: asked for, and not on a
    /// software adapter.
    pub(crate) fn volumetric_clouds_drawn(&self) -> bool {
        self.options.volumetric_clouds != render_model::VolumetricCloudsQuality::Off
            && !self.gpu.is_software()
    }

    /// Whether the scene has fog for volumetric fog to light: a medium with
    /// density, fog volumes or fog regions.
    pub fn has_volumetric_fog(&self) -> bool {
        self.tables.environment.volumetric_fog.density > 0.0
            || !self.tables.environment.fog_volumes.is_empty()
            || !self.tables.environment.fog_regions.is_empty()
    }

    /// The fog regions' cells as this renderer evolved them, waiting for
    /// the GPU: what a renderer built afresh from the same scene (a
    /// rebaseline, a snapshot drawn offline) is seeded with
    /// ([`Self::seed_fog_field`]) so it shows the same wakes. Empty
    /// without regions laid out, and on a device that refuses the readback
    /// (`RendererSettingsReadout::fog_field_readback`).
    pub fn read_fog_field(&self) -> FogField {
        self.volumetric_fog.read_field(&self.gpu)
    }

    /// Starts each fog region `field` holds cells for, at the same place
    /// with the same cells, from them instead of at rest, when it is first
    /// laid out.
    pub fn seed_fog_field(&mut self, field: FogField) {
        self.volumetric_fog.seed_field(field);
    }

    /// Request the indirect light volume, move the one there is, or with
    /// `None` drop it, as `EnvironmentOp::SetIndirectLight` does. A request
    /// bakes after the scene has been still for `probes::DEBOUNCE`.
    pub fn set_indirect_light(&mut self, indirect_light: Option<IndirectLightDescriptor>) {
        self.tables.environment.indirect_light = indirect_light;
        self.tables.parts.light(indirect_light.is_some());
        if self.probes.request(&self.gpu, indirect_light) {
            self.rebind_frame();
        }
    }

    /// The sky, or the light built from it, changed: every brick of the
    /// indirect light volume should follow.
    pub(crate) fn touch_indirect_light(&mut self) {
        if self.probes.mark_probes() {
            self.probes.touch(Instant::now());
        }
    }

    /// Bake the volume's dirty bricks now, on this thread's workers, and
    /// upload them: for tools and tests that want the volume before the
    /// next frame. `None` without a request.
    pub fn bake_indirect_light_now(&mut self) -> Option<IndirectLightReadout> {
        self.tables.environment.indirect_light?;
        // The batch reads the nodes' world state and the sky's light, which a
        // frame would have settled first.
        self.propagate_transforms();
        self.settle_sky(Instant::now(), std::time::Duration::ZERO);
        self.progress_sky_light();
        match self.probe_batch() {
            Poll::Ready(Some(batch)) => self.probes.bake_now(&self.gpu, batch),
            Poll::Ready(None) => self.probes.settle(),
            Poll::Pending => {}
        }
        Some(self.probes.readout())
    }

    pub fn indirect_light_readout(&self) -> IndirectLightReadout {
        self.probes.readout()
    }

    /// Retained table sizes, for diagnostics and tests.
    pub fn mesh_memory(&self) -> MeshMemory {
        let mut memory = MeshMemory::default();
        let mut seen = std::collections::HashSet::new();
        let mut count = |mesh: &tables::GpuMesh| {
            memory.meshes += 1;
            memory.gpu_bytes += mesh.vertices.size + mesh.indices.size();
            if seen.insert(std::sync::Arc::as_ptr(&mesh.cpu)) {
                memory.cpu_geometry_bytes +=
                    (mesh.cpu.positions.len() * 12 + mesh.cpu.indices.len() * 4) as u64;
            }
        };
        self.tables.static_meshes.values().for_each(&mut count);
        self.tables.payload_meshes.values().for_each(&mut count);
        self.for_each_animated_mesh(&mut count);
        memory.static_pool_bytes = self.static_pool.bytes();
        memory
    }

    pub fn shadow_report(&self) -> ShadowReport {
        ShadowReport {
            layers: self.shadows.layers.len(),
            pages: self.shadows.pages(),
            budget: self.options.shadow_budget,
            casting: self.casting.len(),
            skipped: self
                .shadow_candidates
                .iter()
                .filter(|candidate| !self.casting.contains(&candidate.light))
                .map(|candidate| candidate.light.raw())
                .collect(),
            rendered_layers: self.shadows_rendered.0,
            rendered_casters: self.shadows_rendered.1,
            atlas_bytes: self.shadows.atlas_bytes(),
            static_cache_bytes: self.shadows.cache_bytes(),
        }
    }

    /// Render every shadow layer again in the next frame, as if each were
    /// stale: an offline run measures the uncached cost with it.
    pub fn rerender_shadows(&mut self) {
        for layer in &mut self.shadows.layers {
            layer.stale = true;
            layer.cached = None;
        }
    }

    pub fn table_counts(&self) -> TableCounts {
        TableCounts {
            textures: self.tables.textures.len(),
            materials: self.tables.materials.len(),
            static_meshes: self.tables.static_meshes.len(),
            nodes: self.tables.nodes.len(),
            parts: self.tables.parts.meta.iter().flatten().count(),
            lights: self.tables.lights.len(),
            atlases: self.tables.atlases.len(),
            animated_meshes: self.tables.animated_assets.len(),
            animated_instances: self.tables.animated.len(),
            shadow_layers: self.shadows.layers.len(),
            shader_variants: self.layouts.shader_variants(),
        }
    }
}

/// The scene's shadows, for diagnostics.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShadowReport {
    /// Layers in the atlas and pages holding them.
    pub layers: usize,
    pub pages: usize,
    /// The manifest's budget in layers, if it sets one.
    pub budget: Option<u32>,
    /// Lights casting, and those requesting a shadow that the budget left
    /// out (by render handle).
    pub casting: usize,
    pub skipped: Vec<u64>,
    /// Layers re-rendered in the last frame and the casters drawn into them.
    pub rendered_layers: u32,
    pub rendered_casters: u32,
    /// The GPU bytes of the atlas's depth pages, allocated ones included.
    pub atlas_bytes: u64,
    /// The static cache's bytes: an atlas-sized depth array, built once a
    /// light's layer has moving casters; 0 before.
    pub static_cache_bytes: u64,
}

/// Mesh memory: the CPU geometry copies kept for bounds and wireframe, beside
/// the GPU vertex and index bytes of the same meshes (#8849).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MeshMemory {
    pub meshes: usize,
    pub cpu_geometry_bytes: u64,
    pub gpu_bytes: u64,
    /// The static pool's buffers (`mesh_pool.rs`): a second copy of every
    /// static mesh's GPU bytes, which lets draws of different meshes share
    /// one binding.
    pub static_pool_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableCounts {
    pub textures: usize,
    pub materials: usize,
    pub static_meshes: usize,
    pub nodes: usize,
    pub parts: usize,
    pub lights: usize,
    pub atlases: usize,
    pub animated_meshes: usize,
    pub animated_instances: usize,
    pub shadow_layers: usize,
    /// Standard shader feature sets compiled for the world and caster passes.
    pub shader_variants: usize,
}

/// A 1×1 white texture: untextured materials sample it.
fn white_texture(gpu: &Gpu) -> GpuTexture {
    use wgpu::util::DeviceExt;
    let texture = gpu.device.create_texture_with_data(
        &gpu.queue,
        &wgpu::TextureDescriptor {
            label: Some("render-wgpu white"),
            size: target::extent(1, 1),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        &[255; 4],
    );
    GpuTexture {
        view: texture.create_view(&Default::default()),
        texture,
        nearest: false,
        size: (1, 1),
        repeat: false,
        sampler: gpu.device.create_sampler(&Default::default()),
        mipped: None,
    }
}
