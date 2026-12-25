//! The renderer's settings: one declaration, from which the settings a
//! renderer draws with and the partial form (a product's manifest, a
//! player's choices) are both made. docs/renderer-settings.md lists what
//! else a new setting touches.

use serde::{Deserialize, Deserializer, Serialize};

use crate::{
    AmbientOcclusionMode, Antialiasing, GlobalIllumination, ScreenReflectionsQuality,
    VolumetricCloudsQuality, VolumetricFogQuality, WindowMode,
};

/// A value that is always written: serde would read a missing `Option` as
/// `None`.
fn written<'de, D: Deserializer<'de>, T: Deserialize<'de>>(deserializer: D) -> Result<T, D::Error> {
    T::deserialize(deserializer)
}

/// A value that is there, so `null` is a chosen `None`.
fn chosen<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

/// Declares [`RendererSettingsDescriptor`], its defaults and its partial
/// form from one list of fields.
macro_rules! renderer_settings {
    ($($(#[$doc:meta])* $field:ident: $kind:ty = $default:expr,)*) => {
        /// Renderer-wide settings a product selects: which pipeline features
        /// draw and at what quality. The product manifest supplies the
        /// initial values and the `RendererSettings` service changes them at
        /// runtime; the renderer realizes each where the device can and
        /// reports what it refused.
        #[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        pub struct RendererSettingsDescriptor {
            $($(#[$doc])* #[serde(deserialize_with = "written")] pub $field: $kind,)*
        }

        impl RendererSettingsDescriptor {
            pub const DEFAULT: Self = Self { $($field: $default,)* };
        }

        /// Some of the settings: each set field replaces that setting of
        /// what it is applied over. A product's manifest sets some over the
        /// Engine's defaults; the player's choices, stored per install, hold
        /// across sessions and over every `RendererSettings.Set` the product
        /// makes.
        #[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase", default, deny_unknown_fields)]
        pub struct RendererSettingsOverrides {
            $(
                #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "chosen")]
                pub $field: Option<$kind>,
            )*
        }

        impl RendererSettingsOverrides {
            /// `base` with the set fields over it.
            pub fn apply(&self, base: RendererSettingsDescriptor) -> RendererSettingsDescriptor {
                RendererSettingsDescriptor { $($field: self.$field.unwrap_or(base.$field),)* }
            }

            /// `over`'s set fields laid over these.
            pub fn with(&self, over: &Self) -> Self {
                Self { $($field: over.$field.or(self.$field),)* }
            }
        }
    };
}

renderer_settings! {
    /// Render shadow maps for lights whose shadow intent requests them.
    shadows: bool = false,
    /// With `shadows`, the brightest casting sun also shadows the backdrop
    /// (`SetBackdrop`) through cascades of its own.
    backdrop_shadows: bool = true,
    /// A sun's shadow maps are squares about the camera that hold to the
    /// world (render-wgpu `sun_squares.rs`), up to five of them reaching the
    /// light's range, instead of cascades fitted to each view: a shadow
    /// looks the same however the camera turns and moves, and a map is drawn
    /// again only as the camera has gone an eighth of its reach.
    steady_sun_shadows: bool = false,
    /// The ground shades what lies past the sun's cascades, and the sun's
    /// cascades from farther than they reach toward it: a low sun's ridges
    /// throw shadows as long as the heightfield goes. For heightfields the
    /// world draws (not the backdrop, whose cascades span it).
    heightfield_shadows: bool = false,
    /// At most this many shadow layers at once, the requesting lights
    /// chosen by priority then distance from the camera; `None` for no
    /// limit but the device's (its texture array layers bound the atlas).
    shadow_budget: Option<u32> = None,
    /// Which pass darkens where surfaces meet.
    ambient_occlusion: AmbientOcclusionMode = AmbientOcclusionMode::Disabled,
    /// 0 or below draws without occlusion; 1 is the full occlusion, the most
    /// the passes take.
    ambient_occlusion_strength: f32 = 1.0,
    /// How far a surface darkens its neighbours, in world units.
    ambient_occlusion_radius: f32 = 0.75,
    /// How the primary destination smooths its edges: 1, 2 or 4 samples a
    /// pixel, or a temporal stage (TAAU or DLSS).
    antialiasing: Antialiasing = Antialiasing::Msaa4,
    /// The fraction of the primary destination's size the world, viewmodel,
    /// labels and effects draw at before being upscaled into it: 0.33 to 1
    /// (`TEMPORAL_MODES` names the temporal stages').
    render_scale: f32 = 1.0,
    /// Window output waits for the display's refresh before presenting; off
    /// presents as soon as a frame is drawn.
    vsync: bool = true,
    /// How the desktop window shows.
    window_mode: WindowMode = WindowMode::Maximized,
    /// Voxel bodies may be drawn as volumes ([`crate::VoxelVolume`]), whose
    /// cells rays walk through. Without it each is meshes, which cost a slow
    /// GPU a third of that and an edit more CPU. A software adapter draws
    /// them as meshes.
    voxel_volumes: bool = true,
    /// How small the cubes of a scene of cubes may get on the screen, in
    /// pixels: where they would be smaller, wider ones are drawn. 0 draws
    /// every cube.
    smallest_cube: u32 = 2,
    /// Cubes near the viewer show the relief their materials have, cut from
    /// half cubes. Without it they are plain, as they are farther away.
    surface_relief: bool = true,
    /// Bin each world view's lights into view-frustum clusters before
    /// shading, instead of shading every light per fragment. A device
    /// without compute shaders loops regardless.
    clustered_lighting: bool = true,
    /// Test each view's opaque parts against its frustum on the GPU and
    /// draw them indirectly, instead of building the draw list on the CPU. A
    /// device without indirect draws keeps the CPU list regardless.
    gpu_culling: bool = false,
    /// Drop opaque parts and scattered copies (grass, plants, trees) hidden
    /// behind a world view's opaque depth before they draw. The world's
    /// opaque parts are then GPU-culled, those in the frustum unless
    /// `gpu_culling` makes every one a candidate. A device without indirect
    /// draws tests only the copies, and one without compute draws them all.
    occlusion_culling: bool = false,
    /// Light the fog medium and fog volumes in a froxel grid: shafts,
    /// glows and banks the analytic fog cannot draw. A software adapter, or
    /// a device without compute shaders, draws without it.
    volumetric_fog: VolumetricFogQuality = VolumetricFogQuality::Off,
    /// Draw the cloud layer as raymarched clouds with thickness, lit
    /// through themselves, instead of a flat sheet, which a software adapter
    /// draws regardless.
    volumetric_clouds: VolumetricCloudsQuality = VolumetricCloudsQuality::Off,
    /// Water and reflecting materials reflect what the view shows, in
    /// screen space. A software adapter, or a device that cannot bind the
    /// scene's colour copy, reflects the sky's light and the probes alone.
    screen_reflections: ScreenReflectionsQuality = ScreenReflectionsQuality::Low,
    /// The sun's shadows traced as rays against the scene in place of its
    /// shadow cascades. Takes effect on a device made while it is on (a
    /// GPU with ray queries).
    ray_traced_shadows: bool = false,
    /// The light the sun, lamps and spots send straight to the world's
    /// opaque surfaces, each reached by rays in place of its shadow map;
    /// without global illumination, emissive parts' too. Takes effect on a
    /// device made while it is on (a GPU with ray queries).
    ray_traced_direct_light: bool = false,
    /// What reflects the scene, water, glass and the materials that ask for
    /// it, sends a ray where the view does not show what it mirrors. Takes
    /// effect on a device made while it is on (a GPU with ray queries).
    ray_traced_reflections: bool = false,
    /// Trace the world's indirect light in place of the probe volume and
    /// the sky's light. Takes effect on a device made while it is on, in
    /// frames DLSS Ray Reconstruction can denoise.
    global_illumination: GlobalIllumination = GlobalIllumination::Off,
    /// Widen the standard shade stage's specular roughness by how fast the
    /// shading normal turns across the pixel, so glossy highlights on
    /// ripples and curves stay put instead of popping between pixels.
    specular_antialiasing: bool = true,
    /// How many levels sharper (negative) or softer (positive) than its
    /// footprint a minified splat card reads its atlas: −2 to 1. 0 is the
    /// smoothest and shimmers least; −0.5 keeps a far figure's eyes and ink.
    splat_card_level_bias: f32 = -0.5,
    /// The loose vertices of one near character's garments (a GLB's `_HELD`
    /// primitives, a character body's solved slots) move as cloth on the
    /// GPU. The rest, and every garment on a device without 16-bit floats in
    /// shaders, follow the skeleton.
    garment_solving: bool = false,
}

impl RendererSettingsDescriptor {
    /// The smallest render scale: the temporal stage's ultra-performance
    /// mode.
    pub const MIN_RENDER_SCALE: f32 = 0.33;

    /// The range `splat_card_level_bias` draws within.
    pub const SPLAT_CARD_LEVEL_BIAS: std::ops::RangeInclusive<f32> = -2.0..=1.0;

    /// Whether a ray-traced setting is on: a device made for these settings
    /// asks for ray queries, which some GPUs charge startup time and memory
    /// for, so a device made without them refuses these settings.
    pub fn ray_traced(&self) -> bool {
        self.ray_traced_shadows
            || self.ray_traced_direct_light
            || self.ray_traced_reflections
            || self.ambient_occlusion == AmbientOcclusionMode::RayTraced
            || self.global_illumination != GlobalIllumination::Off
    }

    /// Finite numbers, an occlusion radius above 0 and a render scale within
    /// range. A splat card level bias out of its range is only drawn within
    /// it.
    pub fn valid(&self) -> bool {
        self.ambient_occlusion_strength.is_finite()
            && self.ambient_occlusion_radius.is_finite()
            && self.ambient_occlusion_radius > 0.0
            && self.render_scale.is_finite()
            && (Self::MIN_RENDER_SCALE..=1.0).contains(&self.render_scale)
            && self.splat_card_level_bias.is_finite()
    }

    /// These settings as a renderer draws them: the render scale and the
    /// splat card level bias held to their ranges, or their defaults where
    /// they are not numbers. Past 1 a render scale's target could outgrow
    /// the device's texture size, which wgpu refuses.
    pub fn drawn(mut self) -> Self {
        let held = |value: f32, least: f32, most: f32, default: f32| {
            if value.is_finite() {
                value.clamp(least, most)
            } else {
                default
            }
        };
        self.render_scale = held(
            self.render_scale,
            Self::MIN_RENDER_SCALE,
            1.0,
            Self::DEFAULT.render_scale,
        );
        self.splat_card_level_bias = held(
            self.splat_card_level_bias,
            *Self::SPLAT_CARD_LEVEL_BIAS.start(),
            *Self::SPLAT_CARD_LEVEL_BIAS.end(),
            Self::DEFAULT.splat_card_level_bias,
        );
        self
    }
}

impl Default for RendererSettingsDescriptor {
    fn default() -> Self {
        Self::DEFAULT
    }
}
