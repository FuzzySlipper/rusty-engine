//! The renderer settings as options a player chooses (docs/renderer-settings.md,
//! "Video options"): a catalogue that names, groups and bounds every setting
//! the renderer has, presets over it, and the player's choices, which apply
//! over whatever the product asks for.
//!
//! A new renderer setting adds its catalogue entry, its override field and
//! its value mapping here in the commit that adds it, so the video options
//! panel and the feature gallery offer it with no product change.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    AmbientOcclusionMode, Antialiasing, GlobalIllumination, RendererSettingsDescriptor,
    ScreenReflectionsQuality, VolumetricCloudsQuality, VolumetricFogQuality, WindowMode,
};

/// One choice of a [`RendererSettingKind::Choice`] option.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RendererSettingChoice {
    pub value: &'static str,
    pub label: &'static str,
}

/// How an option is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum RendererSettingKind {
    /// On or off: a JSON boolean.
    Toggle,
    /// One of named values: a JSON string.
    Choice {
        choices: &'static [RendererSettingChoice],
    },
    /// A number within a range, in steps: a JSON number.
    Range {
        min: f64,
        max: f64,
        step: f64,
        unit: &'static str,
    },
}

/// One option of the catalogue.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RendererSettingOption {
    /// Stable identity, also the key of the player's stored choice.
    pub id: &'static str,
    pub label: &'static str,
    /// Display, Quality, Lighting or Advanced.
    pub group: &'static str,
    pub description: &'static str,
    #[serde(flatten)]
    pub kind: RendererSettingKind,
    /// A change may take effect only when the product restarts: a device
    /// asks for ray queries as it is made
    /// (`RendererSettingsDescriptor::ray_traced`). The renderer
    /// applies every other setting on its next frame.
    pub restart: bool,
    /// What the setting costs, as measured: a sentence for a menu.
    pub cost: &'static str,
    /// What the feature gallery tries (render-verify `gallery::plan`). A
    /// new feature names its experiment here and joins the gallery with no
    /// gallery change.
    #[serde(skip)]
    pub gallery: GalleryExperiment,
}

/// What the feature gallery tries for an option.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GalleryExperiment {
    /// Not a feature to try: display pacing, or a tuning value.
    None,
    Try {
        /// Each value to show, in the text form `--choose ID=VALUE` takes,
        /// when it changes what the scene draws with.
        values: &'static [&'static str],
        /// Whether `values` are alternative paths rather than levels. A
        /// level is shown only above the scene's own (a scene at 4x shows
        /// no 2x); an alternative is shown whenever the scene draws another
        /// (a scene on distance-field occlusion shows screen space).
        alternatives: bool,
        /// The value "everything on" takes, when the scene's own is none of
        /// `values` (so a scene on one path is not moved to another).
        everything: Option<&'static str>,
        /// A toggle option that must be on for this one to matter.
        requires: Option<&'static str>,
        /// What the scene must hold for the feature to show.
        setup: Option<GallerySetup>,
    },
}

/// What a feature needs from the scene to show in the gallery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GallerySetup {
    /// It lights the scene's fog. Without any, the gallery gives it a thin
    /// stand-in medium, and says so.
    SceneFog,
    /// It draws only what the product sets up (named): the gallery shows it
    /// labelled "needs product setup".
    Product(&'static str),
}

impl RendererSettingKind {
    /// A value in its `--choose` text form as the JSON the option takes.
    pub fn value_of(&self, text: &str) -> Option<Value> {
        match self {
            Self::Toggle => text.parse::<bool>().ok().map(Value::from),
            Self::Choice { choices } => choices
                .iter()
                .any(|choice| choice.value == text)
                .then(|| Value::from(text)),
            Self::Range { .. } => text.parse::<f64>().ok().map(Value::from),
        }
    }

    /// Whether `current` is already `value` or past it: a toggle on, a
    /// choice listed at or after it (for choices that are levels, listed
    /// from least to most), a number at or above it.
    pub fn reaches(&self, current: &Value, value: &Value) -> bool {
        match self {
            Self::Toggle => current == value || current == &Value::Bool(true),
            Self::Choice { choices } => {
                let rank = |value: &Value| {
                    choices
                        .iter()
                        .position(|choice| Some(choice.value) == value.as_str())
                };
                matches!((rank(current), rank(value)), (Some(at), Some(wanted)) if at >= wanted)
            }
            Self::Range { .. } => matches!(
                (current.as_f64(), value.as_f64()),
                (Some(at), Some(wanted)) if at >= wanted
            ),
        }
    }
}

const ANTIALIASING_CHOICES: &[RendererSettingChoice] = &[
    RendererSettingChoice {
        value: "off",
        label: "Off",
    },
    RendererSettingChoice {
        value: "2x",
        label: "2× MSAA",
    },
    RendererSettingChoice {
        value: "4x",
        label: "4× MSAA",
    },
    RendererSettingChoice {
        value: "temporal",
        label: "Temporal (TAA)",
    },
    RendererSettingChoice {
        value: "dlss",
        label: "NVIDIA DLSS",
    },
];

const SHADOW_BUDGET_CHOICES: &[RendererSettingChoice] = &[
    RendererSettingChoice {
        value: "4",
        label: "4 layers",
    },
    RendererSettingChoice {
        value: "8",
        label: "8 layers",
    },
    RendererSettingChoice {
        value: "16",
        label: "16 layers",
    },
    RendererSettingChoice {
        value: "32",
        label: "32 layers",
    },
    RendererSettingChoice {
        value: "none",
        label: "No limit",
    },
];

const AMBIENT_OCCLUSION_CHOICES: &[RendererSettingChoice] = &[
    RendererSettingChoice {
        value: "disabled",
        label: "Off",
    },
    RendererSettingChoice {
        value: "screenSpace",
        label: "Screen space",
    },
    RendererSettingChoice {
        value: "distanceField",
        label: "Distance field (voxel worlds)",
    },
    RendererSettingChoice {
        value: "rayTraced",
        label: "Ray traced",
    },
];

const GLOBAL_ILLUMINATION_CHOICES: &[RendererSettingChoice] = &[
    RendererSettingChoice {
        value: "off",
        label: "Off",
    },
    RendererSettingChoice {
        value: "rayTraced",
        label: "Ray traced",
    },
];

const WINDOW_MODE_CHOICES: &[RendererSettingChoice] = &[
    RendererSettingChoice {
        value: "windowed",
        label: "Windowed",
    },
    RendererSettingChoice {
        value: "maximized",
        label: "Maximized",
    },
    RendererSettingChoice {
        value: "fullscreen",
        label: "Fullscreen",
    },
];

const VOLUMETRIC_FOG_CHOICES: &[RendererSettingChoice] = &[
    RendererSettingChoice {
        value: "off",
        label: "Off",
    },
    RendererSettingChoice {
        value: "low",
        label: "Low",
    },
    RendererSettingChoice {
        value: "high",
        label: "High",
    },
];

/// Every renderer setting, in the order a menu shows them.
/// Measured on CraftSurvive's forest, pond, cave-mouth and lamp views (Den
/// `evidence/rt-cost-10613`).
const RAY_TRACED_SHADOWS_COST: &str = "On CraftSurvive at 2560×1440 on an RTX 3080, a moving view's frame is 0.5 to 3.3 ms shorter than with the sun's shadow maps and a still view's 3.5 to 7 ms longer, since maps that have not moved cost nothing. The acceleration structures hold about 95 MB.";

/// Measured on CraftSurvive's forest, pond, cave-mouth and lamp views (Den
/// `evidence/rt-cost-10613`).
const GLOBAL_ILLUMINATION_COST: &str = "On CraftSurvive at 2560×1440 on an RTX 3080, at DLSS quality the rays take 2.4 to 7.5 ms and Ray Reconstruction 6.8 ms, for still frames of 24 to 31 ms against 13 to 18 ms with TAAU; at native resolution the rays take 5.5 to 16.5 ms and Ray Reconstruction 13.5 ms. The most foliage costs most. The world cache and light tiles hold 92 MiB, and every shown mesh's vertices are copied for the rays.";

/// Measured at 1920×1080 on still water before a wall and on glazed
/// pillars in a lit cave (#11314).
const SCREEN_REFLECTIONS_COST: &str = "At 1920×1080 with 4× multisampling on an RX 9070 XT: still water filling the lower view, Low about 0.18 ms and High about 0.30 ms; five glazed pillars, Low about 0.16 ms and High about 0.20 ms, and 0.28 and 0.42 ms with a reflecting floor filling the lower half as well; about 0.07 ms of it the copy of the scene's colour. Nothing in views without water or reflecting materials.";

/// Measured at 1920×1080 on rippled and flat glossy sheets under a near
/// lamp (#11360).
const SPECULAR_ANTIALIASING_COST: &str = "At 1920×1080 with 4× multisampling on an RX 9070 XT (measured beside another game's GPU load), a rippled glossy sheet filling half the view adds about 0.01 ms to the world pass (0.300 to 0.311 ms). Nothing with it off.";

pub const RENDERER_SETTING_OPTIONS: &[RendererSettingOption] = &[
    RendererSettingOption {
        id: "renderScale",
        label: "Render scale",
        group: "Display",
        description: "Draws the world at a fraction of the screen's resolution and scales it up: lower is faster and softer. With temporal anti-aliasing or DLSS, 1 is native anti-aliasing (TAA or DLAA) and 0.67, 0.58, 0.5 and 0.33 are the quality, balanced, performance and ultra performance modes.",
        kind: RendererSettingKind::Range {
            // `RendererSettingsDescriptor::MIN_RENDER_SCALE`, written as the
            // decimal a player chooses rather than the f32 widened.
            min: 0.33,
            max: 1.0,
            step: 0.01,
            unit: "×",
        },
        restart: false,
        cost: "At 0.75 a CraftSurvive meadow at 1920×1080 on an RX 9070 XT draws in 1.7 ms less (10.7 to 9.0 ms): the world's passes cost about the share of pixels drawn.",
        gallery: GalleryExperiment::Try { values: &["1"], alternatives: false, everything: Some("1"), requires: None, setup: None },
    },
    RendererSettingOption {
        id: "antialiasing",
        label: "Anti-aliasing",
        group: "Display",
        description: "Smooths jagged edges by taking several samples a pixel (MSAA), or by gathering slightly offset frames over time (temporal), which also upscales from a lower render scale. DLSS does the same with NVIDIA's upscaler on RTX graphics cards, and temporal draws where it is unavailable.",
        kind: RendererSettingKind::Choice {
            choices: ANTIALIASING_CHOICES,
        },
        restart: false,
        cost: "4x costs about 0.3 ms over off in a CraftSurvive meadow at 1920×1080 on an RX 9070 XT (world and finish passes). Temporal costs 0.3 ms of its own at 2560×1440 on an RTX 3080 (0.15 to 0.18 ms at 1920×1080); at render scale 0.67 a CraftSurvive forest draws in 10.0 ms against 19.4 ms with 4x at full size.",
        gallery: GalleryExperiment::Try { values: &["4x"], alternatives: false, everything: Some("4x"), requires: None, setup: None },
    },
    RendererSettingOption {
        id: "vsync",
        label: "Vertical sync",
        group: "Display",
        description: "Waits for the display's refresh before showing a frame: no tearing, frame rate capped at the refresh rate.",
        kind: RendererSettingKind::Toggle,
        restart: false,
        cost: "No GPU cost: the frame rate is capped at the display's refresh.",
        gallery: GalleryExperiment::None,
    },
    RendererSettingOption {
        id: "windowMode",
        label: "Window mode",
        group: "Display",
        description: "Shows the game in a window of its own size, maximized, or fullscreen: covering the whole monitor at the desktop's resolution, with no frame.",
        kind: RendererSettingKind::Choice {
            choices: WINDOW_MODE_CHOICES,
        },
        restart: false,
        cost: "No GPU cost beyond drawing the window's size.",
        gallery: GalleryExperiment::None,
    },
    RendererSettingOption {
        id: "shadows",
        label: "Shadows",
        group: "Quality",
        description: "Lights that the game asks to cast shadows do.",
        kind: RendererSettingKind::Toggle,
        restart: false,
        cost: "About 3.6 ms in a CraftSurvive meadow at 1920×1080 on an RX 9070 XT (the sun's cascades 0.5 ms, the rest sampling them in the world pass).",
        gallery: GalleryExperiment::Try { values: &["true"], alternatives: false, everything: Some("true"), requires: None, setup: None },
    },
    RendererSettingOption {
        id: "backdropShadows",
        label: "Backdrop shadows",
        group: "Quality",
        description: "The sun shades distant ranges and valleys in the backdrop the game draws beyond the world.",
        kind: RendererSettingKind::Toggle,
        restart: false,
        cost: "About 0.06 ms with a 64×64 heightfield of ranges at 1280×720 on an RX 9070 XT while the camera moves (its cascades 0.025 ms, the rest sampling them), 0.03 ms while it stands. Nothing without a backdrop.",
        gallery: GalleryExperiment::Try { values: &["true"], alternatives: false, everything: Some("true"), requires: Some("shadows"), setup: Some(GallerySetup::Product("a backdrop (CameraView.SetBackdrop)")) },
    },
    RendererSettingOption {
        id: "shadowBudget",
        label: "Shadow budget",
        group: "Quality",
        description: "How many shadow maps render at once; the nearest and most important lights keep theirs.",
        kind: RendererSettingKind::Choice {
            choices: SHADOW_BUDGET_CHOICES,
        },
        restart: false,
        cost: "No limit cost 0.13 ms more than the meadow's budget at 1920×1080 on an RX 9070 XT; each layer renders only when its casters move.",
        gallery: GalleryExperiment::Try { values: &["none"], alternatives: false, everything: Some("none"), requires: Some("shadows"), setup: None },
    },
    RendererSettingOption {
        id: "splatCardLevelBias",
        label: "Far character sharpness",
        group: "Quality",
        description: "How sharp splat card characters look in the distance. Lower is sharper and keeps faces and painted detail; 0 is the smoothest and flickers least as they move.",
        kind: RendererSettingKind::Range {
            min: -2.0,
            max: 1.0,
            step: 0.25,
            unit: "",
        },
        restart: false,
        cost: "No cost of its own: a minified card reads its atlas's smaller levels at any bias.",
        gallery: GalleryExperiment::None,
    },
    RendererSettingOption {
        id: "ambientOcclusion",
        label: "Ambient occlusion",
        group: "Lighting",
        description: "Darkens corners, creases and the ground under things, where ambient light reaches less.",
        kind: RendererSettingKind::Choice {
            choices: AMBIENT_OCCLUSION_CHOICES,
        },
        restart: false,
        cost: "Screen space 0.6 ms and distance field 0.25 to 0.9 ms at 1920×1080 on an RX 9070 XT, across a voxel canyon, a room and a hotel corridor. Ray traced 0.7 to 2.2 ms and its ray scene 0.5 to 0.8 ms at 2560×1440 on an RTX 3080 across CraftSurvive's forest, pond, cave mouth and lamp, with about 95 MB of acceleration structures.",
        gallery: GalleryExperiment::Try { values: &["screenSpace", "distanceField", "rayTraced"], alternatives: true, everything: Some("screenSpace"), requires: None, setup: None },
    },
    RendererSettingOption {
        id: "ambientOcclusionStrength",
        label: "Occlusion strength",
        group: "Lighting",
        description: "How dark ambient occlusion makes what it darkens.",
        kind: RendererSettingKind::Range {
            min: 0.0,
            max: 2.0,
            step: 0.1,
            unit: "",
        },
        restart: false,
        cost: "No cost of its own.",
        gallery: GalleryExperiment::None,
    },
    RendererSettingOption {
        id: "ambientOcclusionRadius",
        label: "Occlusion radius",
        group: "Lighting",
        description: "How far from a surface ambient occlusion looks for what shades it.",
        kind: RendererSettingKind::Range {
            min: 0.25,
            max: 2.0,
            step: 0.05,
            unit: "m",
        },
        restart: false,
        cost: "No measurable cost: a wider radius samples farther, not more.",
        gallery: GalleryExperiment::None,
    },
    RendererSettingOption {
        id: "volumetricFog",
        label: "Volumetric fog",
        group: "Lighting",
        description: "Fog lit by the sun and lamps through their shadows: light shafts, glowing haze and fog banks. Costs most on large screens.",
        kind: RendererSettingKind::Choice {
            choices: VOLUMETRIC_FOG_CHOICES,
        },
        restart: false,
        cost: "Low 0.05 to 0.16 ms and High 0.08 to 0.37 ms on an RX 9070 XT across a meadow, a canyon, a room and a corridor of 23 shadowed lamps (0.05 to 0.12 and 0.10 to 0.29 on an RTX 3080), at any resolution. Nothing while the scene has no fog.",
        gallery: GalleryExperiment::Try { values: &["low"], alternatives: false, everything: Some("low"), requires: None, setup: Some(GallerySetup::SceneFog) },
    },
    RendererSettingOption {
        id: "volumetricClouds",
        label: "Volumetric clouds",
        group: "Lighting",
        description: "Clouds with depth, lit through themselves, instead of a flat sheet. Costs most on large screens.",
        kind: RendererSettingKind::Choice {
            choices: VOLUMETRIC_FOG_CHOICES,
        },
        restart: false,
        cost: "In a sky-filled view at 1920×1080, Low about 0.7 ms and High about 1.3 ms on an RX 9070 XT (0.35 and 0.65 on an RTX 3080), the flat layer's 0.4 ms included. Nothing without clouds.",
        gallery: GalleryExperiment::Try { values: &["low"], alternatives: false, everything: Some("low"), requires: None, setup: Some(GallerySetup::Product("a cloud layer or regions (CameraView.SetClouds)")) },
    },
    RendererSettingOption {
        id: "screenReflections",
        label: "Screen reflections",
        group: "Lighting",
        description: "Water and glossy surfaces such as ice or wet stone mirror what is on screen around them, such as banks, lamps and cave walls, instead of only the sky. Costs most where they fill the screen.",
        kind: RendererSettingKind::Choice {
            choices: VOLUMETRIC_FOG_CHOICES,
        },
        restart: false,
        cost: SCREEN_REFLECTIONS_COST,
        gallery: GalleryExperiment::Try { values: &["low"], alternatives: false, everything: Some("low"), requires: None, setup: Some(GallerySetup::Product("water materials (MaterialRequest.Water) or reflecting materials (MaterialRequest.ScreenReflection)")) },
    },
    RendererSettingOption {
        id: "specularAntialiasing",
        label: "Glossy highlight smoothing",
        group: "Lighting",
        description: "Softens the bright highlights on rippled water, ice and wet stone where the surface turns faster than a pixel, so they stop flickering from pixel to pixel as the view moves. Glossy surfaces stay glossy.",
        kind: RendererSettingKind::Toggle,
        restart: false,
        cost: SPECULAR_ANTIALIASING_COST,
        gallery: GalleryExperiment::Try { values: &["true"], alternatives: false, everything: Some("true"), requires: None, setup: None },
    },
    RendererSettingOption {
        id: "rayTracedShadows",
        label: "Ray-traced sun shadows",
        group: "Lighting",
        description: "Traces the sun's shadows as rays: crisp contact shadows from every leaf and blade of grass, softened under temporal antialiasing, without the blurred, shimmering edges of shadow maps. Needs a graphics card with ray tracing and a restart.",
        kind: RendererSettingKind::Toggle,
        restart: true,
        cost: RAY_TRACED_SHADOWS_COST,
        gallery: GalleryExperiment::Try { values: &["true"], alternatives: false, everything: None, requires: Some("shadows"), setup: None },
    },
    RendererSettingOption {
        id: "globalIllumination",
        label: "Ray-traced global illumination",
        group: "Lighting",
        description: "Traces the light that bounces between surfaces, in place of the baked light volume: colour from a lit wall on the floor, a cave mouth's glow fading into the dark. Needs DLSS antialiasing on a graphics card with Ray Reconstruction, and a restart.",
        kind: RendererSettingKind::Choice {
            choices: GLOBAL_ILLUMINATION_CHOICES,
        },
        restart: true,
        cost: GLOBAL_ILLUMINATION_COST,
        gallery: GalleryExperiment::Try { values: &["rayTraced"], alternatives: false, everything: None, requires: None, setup: None },
    },
    RendererSettingOption {
        id: "clusteredLighting",
        label: "Clustered lighting",
        group: "Advanced",
        description: "Sorts lights into screen clusters first: much faster with many lights in view, the same with few.",
        kind: RendererSettingKind::Toggle,
        restart: false,
        cost: "The binning pass costs 0.07 to 0.15 ms at 1920×1080 on an RTX 3080, and a world view with no ranged light skips it. With up to four ranged lights the world pass costs what the light loop does; with eight it takes about 0.4 ms against the loop's 1 to 1.3 ms, and Daggerfall's city, with 1,229 lights, 1.1 to 1.8 ms against 22.",
        gallery: GalleryExperiment::Try { values: &["true"], alternatives: false, everything: Some("true"), requires: None, setup: None },
    },
    RendererSettingOption {
        id: "gpuCulling",
        label: "GPU culling",
        group: "Advanced",
        description: "Decides what is in view on the graphics card instead of the processor: helps only very full scenes.",
        kind: RendererSettingKind::Toggle,
        restart: false,
        cost: "Slower in every scene measured at 1920×1080 on an RX 9070 XT: +0.5 ms in a hotel corridor, +0.9 ms in a canyon, +5.8 ms in a CraftSurvive meadow. Only scenes of many thousand parts could gain.",
        gallery: GalleryExperiment::Try { values: &["true"], alternatives: false, everything: Some("true"), requires: None, setup: None },
    },
    RendererSettingOption {
        id: "occlusionCulling",
        label: "Occlusion culling",
        group: "Advanced",
        description: "Skips buildings, props, grass and trees hidden behind nearer walls, buildings and terrain: helps in towns and forests, costs a little in open country.",
        kind: RendererSettingKind::Toggle,
        restart: false,
        cost: "On an RTX 3080 at 1920×1080 with 4× antialiasing: the depth pass and pyramid take 0.2 to 0.3 ms of GPU and the renderer CPU 0.2 to 0.6 ms more. Daggerfall's city world pass fell from 22.1 to 16.6 ms; a CraftSurvive forest's from 11.6 to 10.9 ms; open terrain gained nothing. With clustered lighting a city roughly breaks even.",
        gallery: GalleryExperiment::Try { values: &["true"], alternatives: false, everything: Some("true"), requires: None, setup: None },
    },
];

/// A named set of choices the player can apply at once.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RendererSettingPreset {
    pub id: &'static str,
    pub label: &'static str,
}

pub const RENDERER_SETTING_PRESETS: &[RendererSettingPreset] = &[
    RendererSettingPreset {
        id: "low",
        label: "Low",
    },
    RendererSettingPreset {
        id: "medium",
        label: "Medium",
    },
    RendererSettingPreset {
        id: "high",
        label: "High",
    },
    RendererSettingPreset {
        id: "ultra",
        label: "Ultra",
    },
];

/// The player's choices: each set field replaces the product's request for
/// that setting. Stored per install, so they hold across sessions and over
/// every `RendererSettings.Set` the product makes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct RendererSettingsOverrides {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub render_scale: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub antialiasing: Option<Antialiasing>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vsync: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_mode: Option<WindowMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadows: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backdrop_shadows: Option<bool>,
    /// `Some(None)` is a chosen "no limit".
    #[serde(skip_serializing_if = "Option::is_none", with = "double_option")]
    pub shadow_budget: Option<Option<u32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ambient_occlusion: Option<AmbientOcclusionMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ambient_occlusion_strength: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ambient_occlusion_radius: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volumetric_fog: Option<VolumetricFogQuality>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volumetric_clouds: Option<VolumetricCloudsQuality>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen_reflections: Option<ScreenReflectionsQuality>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ray_traced_shadows: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub global_illumination: Option<GlobalIllumination>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clustered_lighting: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_culling: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub occlusion_culling: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub specular_antialiasing: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub splat_card_level_bias: Option<f32>,
}

/// `Option<Option<T>>` as absent / `null` / a value.
mod double_option {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer, T: Serialize>(
        value: &Option<Option<T>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(inner) => inner.serialize(serializer),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
        deserializer: D,
    ) -> Result<Option<Option<T>>, D::Error> {
        Option::<T>::deserialize(deserializer).map(Some)
    }
}

impl RendererSettingsOverrides {
    /// Whether the player has chosen nothing.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The product's request with the player's choices over it.
    pub fn apply(&self, base: RendererSettingsDescriptor) -> RendererSettingsDescriptor {
        let mut settings = base;
        if let Some(value) = self.render_scale {
            settings.render_scale = value;
        }
        if let Some(value) = self.antialiasing {
            settings.antialiasing = value;
        }
        if let Some(value) = self.vsync {
            settings.vsync = value;
        }
        if let Some(value) = self.window_mode {
            settings.window_mode = value;
        }
        if let Some(value) = self.shadows {
            settings.shadows = value;
        }
        if let Some(value) = self.backdrop_shadows {
            settings.backdrop_shadows = value;
        }
        if let Some(value) = self.shadow_budget {
            settings.shadow_budget = value;
        }
        if let Some(value) = self.ambient_occlusion {
            settings.ambient_occlusion.mode = value;
        }
        if let Some(value) = self.ambient_occlusion_strength {
            settings.ambient_occlusion.strength = value;
        }
        if let Some(value) = self.ambient_occlusion_radius {
            settings.ambient_occlusion.radius = value;
        }
        if let Some(value) = self.volumetric_fog {
            settings.volumetric_fog = value;
        }
        if let Some(value) = self.volumetric_clouds {
            settings.volumetric_clouds = value;
        }
        if let Some(value) = self.screen_reflections {
            settings.screen_reflections = value;
        }
        if let Some(value) = self.global_illumination {
            settings.global_illumination = value;
        }
        if let Some(value) = self.ray_traced_shadows {
            settings.ray_traced_shadows = value;
        }
        if let Some(value) = self.clustered_lighting {
            settings.clustered_lighting = value;
        }
        if let Some(value) = self.gpu_culling {
            settings.gpu_culling = value;
        }
        if let Some(value) = self.occlusion_culling {
            settings.occlusion_culling = value;
        }
        if let Some(value) = self.specular_antialiasing {
            settings.specular_antialiasing = value;
        }
        if let Some(value) = self.splat_card_level_bias {
            settings.splat_card_level_bias = value;
        }
        settings
    }

    /// Whether the player has chosen the option `id`.
    pub fn chosen(&self, id: &str) -> bool {
        match id {
            "renderScale" => self.render_scale.is_some(),
            "antialiasing" => self.antialiasing.is_some(),
            "vsync" => self.vsync.is_some(),
            "windowMode" => self.window_mode.is_some(),
            "shadows" => self.shadows.is_some(),
            "backdropShadows" => self.backdrop_shadows.is_some(),
            "shadowBudget" => self.shadow_budget.is_some(),
            "ambientOcclusion" => self.ambient_occlusion.is_some(),
            "ambientOcclusionStrength" => self.ambient_occlusion_strength.is_some(),
            "ambientOcclusionRadius" => self.ambient_occlusion_radius.is_some(),
            "volumetricFog" => self.volumetric_fog.is_some(),
            "volumetricClouds" => self.volumetric_clouds.is_some(),
            "screenReflections" => self.screen_reflections.is_some(),
            "rayTracedShadows" => self.ray_traced_shadows.is_some(),
            "globalIllumination" => self.global_illumination.is_some(),
            "clusteredLighting" => self.clustered_lighting.is_some(),
            "gpuCulling" => self.gpu_culling.is_some(),
            "occlusionCulling" => self.occlusion_culling.is_some(),
            "specularAntialiasing" => self.specular_antialiasing.is_some(),
            "splatCardLevelBias" => self.splat_card_level_bias.is_some(),
            _ => false,
        }
    }

    /// Chooses `value` for the option `id`, or says why not: an option this
    /// pair does not have, a value of the wrong type (a number an f32 does
    /// not hold among them) or a choice the option does not offer. A number
    /// outside the option's range is chosen as given: the renderer draws
    /// the render scale and the splat card level bias clamped to their
    /// ranges.
    pub fn choose(&mut self, id: &str, value: &Value) -> Result<(), String> {
        let option = RENDERER_SETTING_OPTIONS
            .iter()
            .find(|option| option.id == id)
            .ok_or_else(|| format!("no renderer setting {id}"))?;
        let toggle = || {
            value
                .as_bool()
                .ok_or_else(|| format!("{id} takes true or false"))
        };
        let number = || -> Result<f32, String> {
            let RendererSettingKind::Range { min, max, .. } = option.kind else {
                return Err(format!("{id} is not a range"));
            };
            value
                .as_f64()
                .map(|number| number as f32)
                .filter(|number| number.is_finite())
                .ok_or_else(|| format!("{id} takes a number from {min} to {max}"))
        };
        let choice = || -> Result<&str, String> {
            let RendererSettingKind::Choice { choices } = option.kind else {
                return Err(format!("{id} is not a choice"));
            };
            value
                .as_str()
                .filter(|text| choices.iter().any(|choice| choice.value == *text))
                .ok_or_else(|| {
                    let names: Vec<&str> = choices.iter().map(|choice| choice.value).collect();
                    format!("{id} takes one of {}", names.join(", "))
                })
        };
        match id {
            "renderScale" => self.render_scale = Some(number()?),
            "antialiasing" => {
                self.antialiasing = Antialiasing::from_name(choice()?);
            }
            "vsync" => self.vsync = Some(toggle()?),
            "windowMode" => self.window_mode = WindowMode::from_name(choice()?),
            "shadows" => self.shadows = Some(toggle()?),
            "backdropShadows" => self.backdrop_shadows = Some(toggle()?),
            "shadowBudget" => {
                let text = choice()?;
                self.shadow_budget = Some(text.parse::<u32>().ok());
            }
            "ambientOcclusion" => {
                self.ambient_occlusion = Some(match choice()? {
                    "screenSpace" => AmbientOcclusionMode::ScreenSpace,
                    "distanceField" => AmbientOcclusionMode::DistanceField,
                    "rayTraced" => AmbientOcclusionMode::RayTraced,
                    _ => AmbientOcclusionMode::Disabled,
                })
            }
            "ambientOcclusionStrength" => self.ambient_occlusion_strength = Some(number()?),
            "ambientOcclusionRadius" => self.ambient_occlusion_radius = Some(number()?),
            "volumetricClouds" => {
                self.volumetric_clouds = Some(match choice()? {
                    "low" => VolumetricCloudsQuality::Low,
                    "high" => VolumetricCloudsQuality::High,
                    _ => VolumetricCloudsQuality::Off,
                })
            }
            "screenReflections" => {
                self.screen_reflections = Some(match choice()? {
                    "low" => ScreenReflectionsQuality::Low,
                    "high" => ScreenReflectionsQuality::High,
                    _ => ScreenReflectionsQuality::Off,
                })
            }
            "volumetricFog" => {
                self.volumetric_fog = Some(match choice()? {
                    "low" => VolumetricFogQuality::Low,
                    "high" => VolumetricFogQuality::High,
                    _ => VolumetricFogQuality::Off,
                })
            }
            "clusteredLighting" => self.clustered_lighting = Some(toggle()?),
            "rayTracedShadows" => self.ray_traced_shadows = Some(toggle()?),
            "globalIllumination" => {
                self.global_illumination = Some(match choice()? {
                    "rayTraced" => GlobalIllumination::RayTraced,
                    _ => GlobalIllumination::Off,
                });
            }
            "gpuCulling" => self.gpu_culling = Some(toggle()?),
            "occlusionCulling" => self.occlusion_culling = Some(toggle()?),
            "specularAntialiasing" => self.specular_antialiasing = Some(toggle()?),
            "splatCardLevelBias" => self.splat_card_level_bias = Some(number()?),
            _ => return Err(format!("no renderer setting {id}")),
        }
        Ok(())
    }

    /// Forgets the player's choice for `id`, so the product's request holds.
    pub fn forget(&mut self, id: &str) -> Result<(), String> {
        match id {
            "renderScale" => self.render_scale = None,
            "antialiasing" => self.antialiasing = None,
            "vsync" => self.vsync = None,
            "windowMode" => self.window_mode = None,
            "shadows" => self.shadows = None,
            "backdropShadows" => self.backdrop_shadows = None,
            "shadowBudget" => self.shadow_budget = None,
            "ambientOcclusion" => self.ambient_occlusion = None,
            "ambientOcclusionStrength" => self.ambient_occlusion_strength = None,
            "ambientOcclusionRadius" => self.ambient_occlusion_radius = None,
            "volumetricFog" => self.volumetric_fog = None,
            "volumetricClouds" => self.volumetric_clouds = None,
            "screenReflections" => self.screen_reflections = None,
            "rayTracedShadows" => self.ray_traced_shadows = None,
            "globalIllumination" => self.global_illumination = None,
            "clusteredLighting" => self.clustered_lighting = None,
            "gpuCulling" => self.gpu_culling = None,
            "occlusionCulling" => self.occlusion_culling = None,
            "specularAntialiasing" => self.specular_antialiasing = None,
            "splatCardLevelBias" => self.splat_card_level_bias = None,
            _ => return Err(format!("no renderer setting {id}")),
        }
        Ok(())
    }

    /// The choices a preset makes, over the player's others.
    pub fn preset(id: &str) -> Option<Self> {
        let (scale, antialiasing, budget, occlusion, fog) = match id {
            "low" => (
                0.75,
                Antialiasing::Off,
                Some(4),
                AmbientOcclusionMode::Disabled,
                VolumetricFogQuality::Off,
            ),
            "medium" => (
                1.0,
                Antialiasing::Msaa2,
                Some(8),
                AmbientOcclusionMode::ScreenSpace,
                VolumetricFogQuality::Off,
            ),
            "high" => (
                1.0,
                Antialiasing::Msaa4,
                Some(16),
                AmbientOcclusionMode::ScreenSpace,
                VolumetricFogQuality::Low,
            ),
            "ultra" => (
                1.0,
                Antialiasing::Msaa4,
                None,
                AmbientOcclusionMode::ScreenSpace,
                VolumetricFogQuality::High,
            ),
            _ => return None,
        };
        Some(Self {
            render_scale: Some(scale),
            antialiasing: Some(antialiasing),
            shadows: Some(true),
            shadow_budget: Some(budget),
            ambient_occlusion: Some(occlusion),
            volumetric_fog: Some(fog),
            volumetric_clouds: Some(match fog {
                VolumetricFogQuality::Off => VolumetricCloudsQuality::Off,
                VolumetricFogQuality::Low => VolumetricCloudsQuality::Low,
                VolumetricFogQuality::High => VolumetricCloudsQuality::High,
            }),
            screen_reflections: Some(match fog {
                VolumetricFogQuality::Off => ScreenReflectionsQuality::Off,
                VolumetricFogQuality::Low => ScreenReflectionsQuality::Low,
                VolumetricFogQuality::High => ScreenReflectionsQuality::High,
            }),
            ..Self::default()
        })
    }

    /// `preset`'s choices laid over these.
    pub fn with(&self, preset: &Self) -> Self {
        Self {
            render_scale: preset.render_scale.or(self.render_scale),
            antialiasing: preset.antialiasing.or(self.antialiasing),
            vsync: preset.vsync.or(self.vsync),
            window_mode: preset.window_mode.or(self.window_mode),
            shadows: preset.shadows.or(self.shadows),
            backdrop_shadows: preset.backdrop_shadows.or(self.backdrop_shadows),
            shadow_budget: preset.shadow_budget.or(self.shadow_budget),
            ambient_occlusion: preset.ambient_occlusion.or(self.ambient_occlusion),
            ambient_occlusion_strength: preset
                .ambient_occlusion_strength
                .or(self.ambient_occlusion_strength),
            ambient_occlusion_radius: preset
                .ambient_occlusion_radius
                .or(self.ambient_occlusion_radius),
            volumetric_fog: preset.volumetric_fog.or(self.volumetric_fog),
            volumetric_clouds: preset.volumetric_clouds.or(self.volumetric_clouds),
            screen_reflections: preset.screen_reflections.or(self.screen_reflections),
            ray_traced_shadows: preset.ray_traced_shadows.or(self.ray_traced_shadows),
            global_illumination: preset.global_illumination.or(self.global_illumination),
            clustered_lighting: preset.clustered_lighting.or(self.clustered_lighting),
            gpu_culling: preset.gpu_culling.or(self.gpu_culling),
            occlusion_culling: preset.occlusion_culling.or(self.occlusion_culling),
            specular_antialiasing: preset.specular_antialiasing.or(self.specular_antialiasing),
            splat_card_level_bias: preset.splat_card_level_bias.or(self.splat_card_level_bias),
        }
    }
}

/// The value of option `id` in `settings`, as the catalogue writes it.
pub fn renderer_setting_value(settings: &RendererSettingsDescriptor, id: &str) -> Option<Value> {
    Some(match id {
        "renderScale" => Value::from(round_to(settings.render_scale as f64, 0.01)),
        "antialiasing" => Value::from(settings.antialiasing.name()),
        "vsync" => Value::from(settings.vsync),
        "windowMode" => Value::from(settings.window_mode.name()),
        "shadows" => Value::from(settings.shadows),
        "backdropShadows" => Value::from(settings.backdrop_shadows),
        "shadowBudget" => Value::from(
            settings
                .shadow_budget
                .map_or_else(|| "none".to_owned(), |budget| budget.to_string()),
        ),
        "ambientOcclusion" => Value::from(match settings.ambient_occlusion.mode {
            AmbientOcclusionMode::Disabled => "disabled",
            AmbientOcclusionMode::ScreenSpace => "screenSpace",
            AmbientOcclusionMode::DistanceField => "distanceField",
            AmbientOcclusionMode::RayTraced => "rayTraced",
        }),
        "ambientOcclusionStrength" => {
            Value::from(round_to(settings.ambient_occlusion.strength as f64, 0.01))
        }
        "ambientOcclusionRadius" => {
            Value::from(round_to(settings.ambient_occlusion.radius as f64, 0.01))
        }
        "volumetricClouds" => Value::from(match settings.volumetric_clouds {
            VolumetricCloudsQuality::Off => "off",
            VolumetricCloudsQuality::Low => "low",
            VolumetricCloudsQuality::High => "high",
        }),
        "screenReflections" => Value::from(match settings.screen_reflections {
            ScreenReflectionsQuality::Off => "off",
            ScreenReflectionsQuality::Low => "low",
            ScreenReflectionsQuality::High => "high",
        }),
        "volumetricFog" => Value::from(match settings.volumetric_fog {
            VolumetricFogQuality::Off => "off",
            VolumetricFogQuality::Low => "low",
            VolumetricFogQuality::High => "high",
        }),
        "clusteredLighting" => Value::from(settings.clustered_lighting),
        "rayTracedShadows" => Value::from(settings.ray_traced_shadows),
        "globalIllumination" => Value::from(match settings.global_illumination {
            GlobalIllumination::Off => "off",
            GlobalIllumination::RayTraced => "rayTraced",
        }),
        "gpuCulling" => Value::from(settings.gpu_culling),
        "occlusionCulling" => Value::from(settings.occlusion_culling),
        "specularAntialiasing" => Value::from(settings.specular_antialiasing),
        "splatCardLevelBias" => Value::from(round_to(settings.splat_card_level_bias as f64, 0.01)),
        _ => return None,
    })
}

fn round_to(value: f64, step: f64) -> f64 {
    (value / step).round() * step
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_option_has_a_value_and_can_be_chosen_and_forgotten() {
        let settings = RendererSettingsDescriptor::DEFAULT;
        for option in RENDERER_SETTING_OPTIONS {
            let value = renderer_setting_value(&settings, option.id)
                .unwrap_or_else(|| panic!("{} has no value", option.id));
            let mut overrides = RendererSettingsOverrides::default();
            overrides
                .choose(option.id, &value)
                .unwrap_or_else(|error| panic!("{}: {error}", option.id));
            assert!(overrides.chosen(option.id), "{}", option.id);
            assert_eq!(overrides.apply(settings), settings, "{}", option.id);
            overrides.forget(option.id).unwrap();
            assert!(overrides.is_empty(), "{}", option.id);
        }
    }

    #[test]
    fn choices_apply_over_the_product_request() {
        let mut overrides = RendererSettingsOverrides::default();
        overrides.choose("antialiasing", &json!("off")).unwrap();
        overrides
            .choose("ambientOcclusion", &json!("screenSpace"))
            .unwrap();
        overrides.choose("shadowBudget", &json!("none")).unwrap();
        overrides.choose("renderScale", &json!(0.75)).unwrap();
        let base = RendererSettingsDescriptor {
            shadow_budget: Some(8),
            ..RendererSettingsDescriptor::DEFAULT
        };
        let applied = overrides.apply(base);
        assert_eq!(applied.antialiasing, Antialiasing::Off);
        assert_eq!(
            applied.ambient_occlusion.mode,
            AmbientOcclusionMode::ScreenSpace
        );
        assert_eq!(applied.shadow_budget, None);
        assert_eq!(applied.render_scale, 0.75);
        assert_eq!(applied.vsync, base.vsync);
        assert!(applied.valid());
    }

    #[test]
    fn unknown_choices_and_values_of_the_wrong_type_are_refused_and_numbers_chosen_as_given() {
        let mut overrides = RendererSettingsOverrides::default();
        assert!(overrides.choose("antialiasing", &json!("8x")).is_err());
        assert!(overrides.choose("vsync", &json!("yes")).is_err());
        assert!(overrides.choose("renderScale", &json!("half")).is_err());
        assert!(overrides.choose("renderScale", &json!(1e39)).is_err());
        assert!(overrides.choose("bloom", &json!(true)).is_err());
        assert!(overrides.is_empty());
        assert_eq!(overrides.choose("renderScale", &json!(0.25)), Ok(()));
        assert_eq!(overrides.render_scale, Some(0.25));
        assert_eq!(
            overrides.choose("ambientOcclusionRadius", &json!(0)),
            Ok(())
        );
        assert_eq!(overrides.ambient_occlusion_radius, Some(0.0));
    }

    #[test]
    fn antialiasing_is_stored_by_name_and_reads_a_stored_sample_count() {
        let mut overrides = RendererSettingsOverrides::default();
        overrides
            .choose("antialiasing", &json!("temporal"))
            .unwrap();
        overrides.choose("renderScale", &json!(0.33)).unwrap();
        let text = serde_json::to_string(&overrides).unwrap();
        assert_eq!(text, r#"{"renderScale":0.33,"antialiasing":"temporal"}"#);
        assert_eq!(
            serde_json::from_str::<RendererSettingsOverrides>(&text).unwrap(),
            overrides
        );
        let stored: RendererSettingsOverrides =
            serde_json::from_str(r#"{"antialiasing":2}"#).unwrap();
        assert_eq!(stored.antialiasing, Some(Antialiasing::Msaa2));
        assert!(
            serde_json::from_str::<RendererSettingsOverrides>(r#"{"antialiasing":3}"#).is_err()
        );
        assert!(overrides.apply(RendererSettingsDescriptor::DEFAULT).valid());
    }

    #[test]
    fn the_store_round_trips_including_a_chosen_no_limit() {
        let mut overrides = RendererSettingsOverrides::default();
        overrides.choose("shadowBudget", &json!("none")).unwrap();
        overrides.choose("vsync", &json!(false)).unwrap();
        let text = serde_json::to_string(&overrides).unwrap();
        assert_eq!(text, r#"{"vsync":false,"shadowBudget":null}"#);
        let read: RendererSettingsOverrides = serde_json::from_str(&text).unwrap();
        assert_eq!(read, overrides);
        assert_eq!(
            serde_json::from_str::<RendererSettingsOverrides>("{}").unwrap(),
            RendererSettingsOverrides::default()
        );
    }

    #[test]
    fn presets_lay_over_other_choices() {
        let mut overrides = RendererSettingsOverrides::default();
        overrides.choose("vsync", &json!(false)).unwrap();
        let low = RendererSettingsOverrides::preset("low").unwrap();
        let chosen = overrides.with(&low);
        assert_eq!(chosen.vsync, Some(false));
        assert_eq!(chosen.antialiasing, Some(Antialiasing::Off));
        for preset in RENDERER_SETTING_PRESETS {
            let applied = RendererSettingsOverrides::preset(preset.id)
                .unwrap()
                .apply(RendererSettingsDescriptor::DEFAULT);
            assert!(applied.valid(), "{}", preset.id);
        }
    }

    #[test]
    fn the_catalogue_serializes_its_kinds() {
        let json = serde_json::to_value(RENDERER_SETTING_OPTIONS).unwrap();
        assert_eq!(json[0]["id"], "renderScale");
        assert_eq!(json[0]["kind"], "range");
        assert_eq!(json[1]["kind"], "choice");
        assert_eq!(json[1]["choices"][0]["value"], "off");
        assert_eq!(json[2]["kind"], "toggle");
    }
}
