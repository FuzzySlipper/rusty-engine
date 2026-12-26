//! The renderer settings as options a player chooses (docs/renderer-settings.md,
//! "Video options"): a catalogue that names, groups and bounds every setting
//! the renderer has, presets over it, and the player's choices, which apply
//! over whatever the product asks for.
//!
//! A new renderer setting adds its catalogue entry here, so the options menu
//! and the feature gallery offer it with no product change. The entry
//! says how a menu shows it; its type, default and stored form are its
//! declaration's (`settings.rs`).

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{Map, Value};

use crate::{
    AmbientOcclusionMode, Antialiasing, RendererSettingsDescriptor, RendererSettingsOverrides,
    SceneKind, ScreenReflectionsQuality, VolumetricCloudsQuality, VolumetricFogQuality,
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
    /// Stable identity: the setting's field in [`RendererSettingsDescriptor`]
    /// as serde writes it, and so the key of the player's stored choice.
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
    /// Whether the setting is cheap or dear, and when: a sentence for a player
    /// of any game. What was measured is in docs/performance.md.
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
    /// Not a feature to try: display pacing, a tuning value, or motion no
    /// still shows.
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

const SMALLEST_CUBE_CHOICES: &[RendererSettingChoice] = &[
    RendererSettingChoice {
        value: "0",
        label: "Every cube",
    },
    RendererSettingChoice {
        value: "1",
        label: "Finest (1 pixel)",
    },
    RendererSettingChoice {
        value: "2",
        label: "Fine (2 pixels)",
    },
    RendererSettingChoice {
        value: "3",
        label: "Coarse (3 pixels)",
    },
    RendererSettingChoice {
        value: "4",
        label: "Coarsest (4 pixels)",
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
        cost: "Lowering it saves much on a slow graphics card or a large screen.",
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
        cost: "MSAA costs a little, more with more samples. Temporal costs a little too, and with a lower render scale the game runs faster than at full size.",
        gallery: GalleryExperiment::Try { values: &["4x"], alternatives: false, everything: Some("4x"), requires: None, setup: None },
    },
    RendererSettingOption {
        id: "vsync",
        label: "Vertical sync",
        group: "Display",
        description: "Waits for the display's refresh before showing a frame: no tearing, frame rate capped at the refresh rate.",
        kind: RendererSettingKind::Toggle,
        restart: false,
        cost: "Costs nothing: the frame rate is held to the display's.",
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
        cost: "A larger window costs more to draw.",
        gallery: GalleryExperiment::None,
    },
    RendererSettingOption {
        id: "shadows",
        label: "Shadows",
        group: "Quality",
        description: "Lights that the game asks to cast shadows do.",
        kind: RendererSettingKind::Toggle,
        restart: false,
        cost: "Costs much: everything in view is checked for shade.",
        gallery: GalleryExperiment::Try { values: &["true"], alternatives: false, everything: Some("true"), requires: None, setup: None },
    },
    RendererSettingOption {
        id: "backdropShadows",
        label: "Backdrop shadows",
        group: "Quality",
        description: "The sun shades distant ranges and valleys in the backdrop the game draws beyond the world.",
        kind: RendererSettingKind::Toggle,
        restart: false,
        cost: "Costs next to nothing.",
        gallery: GalleryExperiment::Try { values: &["true"], alternatives: false, everything: Some("true"), requires: Some("shadows"), setup: Some(GallerySetup::Product("a backdrop (CameraView.SetBackdrop)")) },
    },
    RendererSettingOption {
        id: "steadySunShadows",
        label: "Steady sun shadows",
        group: "Quality",
        description: "The sun's shadows hold still on the ground as you move and look around, and reach further at the same cost.",
        kind: RendererSettingKind::Toggle,
        restart: false,
        cost: "Costs less than the shadows it replaces, and holds a little more graphics memory.",
        gallery: GalleryExperiment::Try { values: &["true"], alternatives: false, everything: Some("true"), requires: Some("shadows"), setup: Some(GallerySetup::Product("a sun that casts (LightShadowIntent.Requested)")) },
    },
    RendererSettingOption {
        id: "heightfieldShadows",
        label: "Long terrain shadows",
        group: "Quality",
        description: "Distant ridges throw their full shadows across the land when the sun is low.",
        kind: RendererSettingKind::Toggle,
        restart: false,
        cost: "Costs little.",
        gallery: GalleryExperiment::Try { values: &["true"], alternatives: false, everything: Some("true"), requires: Some("shadows"), setup: Some(GallerySetup::Product("a heightfield (engine.Heightfield) under a shadowed sun")) },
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
        cost: "Costs little while the things around the lights stand still, and more the more of them move.",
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
        cost: "Costs nothing.",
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
        cost: "Screen space and distance field cost a little. Ray traced costs more, and graphics memory too.",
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
        cost: "Costs nothing.",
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
        cost: "Costs nothing.",
        gallery: GalleryExperiment::None,
    },
    RendererSettingOption {
        id: "volumetricFog",
        label: "Volumetric fog",
        group: "Lighting",
        description: "Fog lit by the sun and lamps through their shadows: light shafts, glowing haze and fog banks.",
        kind: RendererSettingKind::Choice {
            choices: VOLUMETRIC_FOG_CHOICES,
        },
        restart: false,
        cost: "Low costs little and High about twice that. Nothing where there is no fog.",
        gallery: GalleryExperiment::Try { values: &["low"], alternatives: false, everything: Some("low"), requires: None, setup: Some(GallerySetup::SceneFog) },
    },
    RendererSettingOption {
        id: "volumetricClouds",
        label: "Volumetric clouds",
        group: "Lighting",
        description: "Clouds, storms and their rain with depth, lit through themselves, instead of a flat sheet.",
        kind: RendererSettingKind::Choice {
            choices: VOLUMETRIC_FOG_CHOICES,
        },
        restart: false,
        cost: "Costs a fair amount, High a little more than Low, and about twice as much under a storm. Most on large screens. Nothing without clouds.",
        gallery: GalleryExperiment::Try { values: &["low"], alternatives: false, everything: Some("low"), requires: None, setup: Some(GallerySetup::Product("a cloud layer or regions (CameraView.SetClouds)")) },
    },
    RendererSettingOption {
        id: "screenReflections",
        label: "Screen reflections",
        group: "Lighting",
        description: "Water and glossy surfaces such as ice or wet stone mirror what is on screen around them, such as banks, lamps and cave walls, instead of only the sky.",
        kind: RendererSettingKind::Choice {
            choices: VOLUMETRIC_FOG_CHOICES,
        },
        restart: false,
        cost: "Low costs little and High up to twice that, most where water and glossy surfaces fill the screen. Nothing where there are none.",
        gallery: GalleryExperiment::Try { values: &["low"], alternatives: false, everything: Some("low"), requires: None, setup: Some(GallerySetup::Product("water materials (MaterialRequest.Water) or reflecting materials (MaterialRequest.ScreenReflection)")) },
    },
    RendererSettingOption {
        id: "specularAntialiasing",
        label: "Glossy highlight smoothing",
        group: "Lighting",
        description: "Softens the bright highlights on rippled water, ice and wet stone where the surface turns faster than a pixel, so they stop flickering from pixel to pixel as the view moves. Glossy surfaces stay glossy.",
        kind: RendererSettingKind::Toggle,
        restart: false,
        cost: "Costs next to nothing.",
        gallery: GalleryExperiment::Try { values: &["true"], alternatives: false, everything: Some("true"), requires: None, setup: None },
    },
    RendererSettingOption {
        id: "rayTracedShadows",
        label: "Ray-traced sun shadows",
        group: "Lighting",
        description: "Traces the sun's shadows as rays: crisp contact shadows from every leaf and blade of grass, softened under temporal antialiasing, without the blurred, shimmering edges of shadow maps. Needs a graphics card with ray tracing and a restart.",
        kind: RendererSettingKind::Toggle,
        restart: true,
        cost: "While you move, as fast as shadow maps or faster. While you stand still, slower. Needs more graphics memory.",
        gallery: GalleryExperiment::Try { values: &["true"], alternatives: false, everything: None, requires: Some("shadows"), setup: None },
    },
    RendererSettingOption {
        id: "rayTracedDirectLight",
        label: "Ray-traced direct light",
        group: "Lighting",
        description: "Reaches every solid surface with rays from the sun and the lamps in place of shadow maps: every lamp throws its own shadow, however many there are, down to the contact. Needs a graphics card with ray tracing and a restart.",
        kind: RendererSettingKind::Toggle,
        restart: true,
        cost: "Costs much. Compared with shadow maps it does best among many lamps and while you move, and is slower while you stand still.",
        gallery: GalleryExperiment::Try { values: &["true"], alternatives: false, everything: None, requires: Some("shadows"), setup: None },
    },
    RendererSettingOption {
        id: "rayTracedReflections",
        label: "Ray-traced reflections",
        group: "Lighting",
        description: "Sends a ray wherever water, glass or a glossy surface mirrors something the view does not show: a tower stays in the pond when it leaves the screen. Needs a graphics card with ray tracing and a restart.",
        kind: RendererSettingKind::Toggle,
        restart: true,
        cost: "Costs a little for a pond and much where wet ground fills the view.",
        gallery: GalleryExperiment::Try { values: &["true"], alternatives: false, everything: None, requires: None, setup: Some(GallerySetup::Product("water, glass or glossy materials (MaterialRequest.ScreenReflection)")) },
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
        cost: "One of the dearest settings, most of all among dense plants. A lower render scale takes much of that back. Needs more graphics memory.",
        gallery: GalleryExperiment::Try { values: &["rayTraced"], alternatives: false, everything: None, requires: None, setup: None },
    },
    RendererSettingOption {
        id: "voxelVolumes",
        label: "Voxel debris as volumes",
        group: "Quality",
        description: "Draws broken walls and flying debris straight from their voxels. Off, they are drawn as meshes and look the same: much faster on an older graphics card, with a little more work for the processor in a firefight.",
        kind: RendererSettingKind::Toggle,
        restart: false,
        cost: "Costs much on an older graphics card while walls break.",
        gallery: GalleryExperiment::None,
    },
    RendererSettingOption {
        id: SMALLEST_CUBE,
        label: "Distant cubes",
        group: "Quality",
        description: "How small the cubes the world is made of may look in the distance before larger ones stand in for them. Finer keeps more detail far away; coarser is faster and flickers less.",
        kind: RendererSettingKind::Choice {
            choices: SMALLEST_CUBE_CHOICES,
        },
        restart: false,
        cost: "Drawing every cube costs much more in wide views, and many times the graphics memory.",
        gallery: GalleryExperiment::None,
    },
    RendererSettingOption {
        id: "surfaceRelief",
        label: "Surface relief",
        group: "Quality",
        description: "Walls and floors made of cubes show rivets, planks and seams as real depth near you, where the game has them. Off, they are flat; what breaks is the same.",
        kind: RendererSettingKind::Toggle,
        restart: false,
        cost: "Costs a little, more with MSAA.",
        gallery: GalleryExperiment::None,
    },
    RendererSettingOption {
        id: "garmentSolving",
        label: "Cloth simulation",
        group: "Quality",
        description: "Skirts, robes and cloaks of the character nearest you swing, drape and rest on the body, where the game has clothes made for it. Otherwise they follow the skeleton.",
        kind: RendererSettingKind::Toggle,
        restart: false,
        cost: "One of the dearest settings, whatever the size of the screen. Nothing while nobody near you wears such clothes.",
        gallery: GalleryExperiment::None,
    },
    RendererSettingOption {
        id: "clusteredLighting",
        label: "Clustered lighting",
        group: "Advanced",
        description: "Sorts lights into screen clusters first: much faster with many lights in view, the same with few.",
        kind: RendererSettingKind::Toggle,
        restart: false,
        cost: "Costs next to nothing with few lights, and saves much with many.",
        gallery: GalleryExperiment::Try { values: &["true"], alternatives: false, everything: Some("true"), requires: None, setup: None },
    },
    RendererSettingOption {
        id: "gpuCulling",
        label: "GPU culling",
        group: "Advanced",
        description: "Decides what is in view on the graphics card instead of the processor: helps only very full scenes.",
        kind: RendererSettingKind::Toggle,
        restart: false,
        cost: "Mostly costs more than it saves.",
        gallery: GalleryExperiment::Try { values: &["true"], alternatives: false, everything: Some("true"), requires: None, setup: None },
    },
    RendererSettingOption {
        id: "occlusionCulling",
        label: "Occlusion culling",
        group: "Advanced",
        description: "Skips buildings, props, grass and trees hidden behind nearer walls, buildings and terrain: helps in towns and forests, costs a little in open country.",
        kind: RendererSettingKind::Toggle,
        restart: false,
        cost: "Costs a little, also for the processor. Saves more than that where walls and buildings hide much.",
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

impl RendererSettingsOverrides {
    /// Whether the player has chosen nothing.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The settings a product's project sets: `product.json`'s
    /// `renderer.settings`, the text of each MSBuild property under its
    /// option's id. An error names the property.
    pub fn from_properties(properties: &BTreeMap<String, String>) -> Result<Self, String> {
        let mut settings = Self::default();
        for (id, text) in properties {
            let option = setting_option(id)?;
            let refused =
                |takes: String| format!("{} must be {takes}, not `{text}`.", property(id));
            let value = match option.kind {
                // Any count, where a menu names a few.
                _ if id == SHADOW_BUDGET => match text.parse::<u32>() {
                    Ok(0) => Value::Null,
                    Ok(layers) => Value::from(layers),
                    Err(_) => {
                        return Err(refused(
                            "a whole number of shadow layers (0 for no limit)".to_owned(),
                        ))
                    }
                },
                _ if id == SMALLEST_CUBE => text.parse::<u32>().map(Value::from).map_err(|_| {
                    refused("a whole number of pixels (0 for every cube)".to_owned())
                })?,
                RendererSettingKind::Toggle => match text.as_str() {
                    "enabled" => Value::from(true),
                    "disabled" => Value::from(false),
                    _ => return Err(refused("enabled or disabled".to_owned())),
                },
                RendererSettingKind::Choice { choices } => choices
                    .iter()
                    .find(|choice| property_text(choice.value) == text)
                    .map(|choice| Value::from(choice.value))
                    .ok_or_else(|| {
                        let names: Vec<&str> = choices
                            .iter()
                            .map(|choice| property_text(choice.value))
                            .collect();
                        refused(format!("one of {}", names.join(", ")))
                    })?,
                RendererSettingKind::Range { min, max, .. } => {
                    let refused = || refused(format!("a number from {min} to {max}"));
                    // Beyond a menu's range only where the renderer draws it
                    // as asked: an occlusion radius of 3 m.
                    let number = text.parse::<f32>().map_err(|_| refused())?;
                    let mut alone = Self::default();
                    alone.replace(id, Some(Value::from(number)))?;
                    let asked = alone.apply(RendererSettingsDescriptor::DEFAULT);
                    if !asked.valid() || asked.drawn() != asked {
                        return Err(refused());
                    }
                    Value::from(number)
                }
            };
            settings.replace(id, Some(value))?;
        }
        Ok(settings)
    }

    /// Whether the player has chosen the option `id`.
    pub fn chosen(&self, id: &str) -> bool {
        fields(self).contains_key(id)
    }

    /// Chooses `value` for the option `id`, or says why not: an option this
    /// pair does not have, a value of the wrong type (a number an f32 does
    /// not hold among them) or a choice the option does not offer. A number
    /// outside the option's range is chosen as given: the renderer draws
    /// the render scale and the splat card level bias clamped to their
    /// ranges.
    pub fn choose(&mut self, id: &str, value: &Value) -> Result<(), String> {
        let value = match setting_option(id)?.kind {
            RendererSettingKind::Toggle => value
                .is_boolean()
                .then(|| value.clone())
                .ok_or_else(|| format!("{id} takes true or false"))?,
            RendererSettingKind::Range { min, max, .. } => value
                .as_f64()
                .map(|number| number as f32)
                .filter(|number| number.is_finite())
                .map(Value::from)
                .ok_or_else(|| format!("{id} takes a number from {min} to {max}"))?,
            RendererSettingKind::Choice { choices } => {
                let text = value
                    .as_str()
                    .filter(|text| choices.iter().any(|choice| choice.value == *text))
                    .ok_or_else(|| {
                        let names: Vec<&str> = choices.iter().map(|choice| choice.value).collect();
                        format!("{id} takes one of {}", names.join(", "))
                    })?;
                if id == SHADOW_BUDGET || id == SMALLEST_CUBE {
                    text.parse::<u32>().map_or(Value::Null, Value::from)
                } else {
                    Value::from(text)
                }
            }
        };
        self.replace(id, Some(value))
    }

    /// Forgets the player's choice for `id`, so the product's request holds.
    pub fn forget(&mut self, id: &str) -> Result<(), String> {
        setting_option(id)?;
        self.replace(id, None)
    }

    /// Puts `value`, as serde writes the field, in the field `id`, or
    /// empties it.
    fn replace(&mut self, id: &str, value: Option<Value>) -> Result<(), String> {
        let mut fields = fields(self);
        match value {
            Some(value) => fields.insert(id.to_owned(), value),
            None => fields.remove(id),
        };
        *self = serde_json::from_value(Value::Object(fields))
            .map_err(|error| format!("{id}: {error}"))?;
        Ok(())
    }

    /// The choices a preset makes, over the player's others.
    pub fn preset(id: &str) -> Option<Self> {
        let (scale, antialiasing, budget, occlusion, fog) = match id {
            // Temporal antialiasing costs less than the pixels it stands in for.
            "low" => (
                0.5,
                Antialiasing::Temporal,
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
            voxel_volumes: Some(id != "low"),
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
            garment_solving: Some(id == "ultra"),
            ..Self::default()
        })
    }
}

impl RendererSettingsDescriptor {
    /// Every setting by its option's id, as serde writes it: a shadow budget
    /// of no limit is `null`. A number has the decimals that name it.
    pub fn values(&self) -> Map<String, Value> {
        let mut values = fields(self);
        for value in values.values_mut() {
            // serde_json widens an f32's binary digits: 0.33 as 0.3300000131.
            if let Some(number) = value.as_f64().filter(|_| value.is_f64()) {
                *value = (number as f32)
                    .to_string()
                    .parse::<f64>()
                    .map_or(Value::Null, Value::from);
            }
        }
        values
    }
}

/// The options whose product and menu forms are their own: a count, or none,
/// and a count.
const SHADOW_BUDGET: &str = "shadowBudget";
const SMALLEST_CUBE: &str = "smallestCube";

/// What setting `id` is about, where it does nothing to a scene without it.
pub fn renderer_setting_kind(id: &str) -> Option<SceneKind> {
    Some(match id {
        "backdropShadows" => SceneKind::Backdrop,
        "heightfieldShadows" => SceneKind::Heightfields,
        "splatCardLevelBias" => SceneKind::SplatCharacters,
        "volumetricFog" => SceneKind::Fog,
        "volumetricClouds" => SceneKind::Clouds,
        SMALLEST_CUBE => SceneKind::Cubes,
        "surfaceRelief" => SceneKind::Relief,
        "voxelVolumes" => SceneKind::VoxelVolumes,
        "garmentSolving" => SceneKind::Garments,
        _ => return None,
    })
}

fn setting_option(id: &str) -> Result<&'static RendererSettingOption, String> {
    RENDERER_SETTING_OPTIONS
        .iter()
        .find(|option| option.id == id)
        .ok_or_else(|| format!("no renderer setting {id}"))
}

/// The MSBuild property a project sets option `id` with.
fn property(id: &str) -> String {
    let name = if id == "shadows" { "sceneShadows" } else { id };
    let (first, rest) = name.split_at(1);
    format!("RustyEngineProduct{}{rest}", first.to_uppercase())
}

/// A choice as its MSBuild property writes it: `enabled` ambient occlusion
/// is the screen-space pass.
fn property_text(choice: &'static str) -> &'static str {
    match choice {
        "screenSpace" => "enabled",
        choice => choice,
    }
}

/// The settings as serde writes them.
fn fields(settings: &impl Serialize) -> Map<String, Value> {
    match serde_json::to_value(settings) {
        Ok(Value::Object(fields)) => fields,
        _ => Map::new(),
    }
}

/// The value of option `id` in `settings`, as the catalogue writes it.
pub fn renderer_setting_value(settings: &RendererSettingsDescriptor, id: &str) -> Option<Value> {
    let value = settings.values().remove(id)?;
    Some(match (id, value) {
        (SHADOW_BUDGET, Value::Null) => Value::from("none"),
        (SHADOW_BUDGET | SMALLEST_CUBE, count) => Value::from(count.to_string()),
        (_, value) => value,
    })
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

    /// A figure is one scene's on one card, and the note is read in every game.
    #[test]
    fn a_note_on_cost_has_words_and_no_figures() {
        for option in RENDERER_SETTING_OPTIONS {
            assert!(!option.cost.is_empty(), "{}", option.id);
            assert!(
                !option.cost.contains(|at: char| at.is_ascii_digit()),
                "{}: {}",
                option.id,
                option.cost
            );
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
        overrides.choose("smallestCube", &json!("4")).unwrap();
        let base = RendererSettingsDescriptor {
            shadow_budget: Some(8),
            ..RendererSettingsDescriptor::DEFAULT
        };
        let applied = overrides.apply(base);
        assert_eq!(applied.antialiasing, Antialiasing::Off);
        assert_eq!(applied.ambient_occlusion, AmbientOcclusionMode::ScreenSpace);
        assert_eq!(applied.shadow_budget, None);
        assert_eq!(applied.render_scale, 0.75);
        assert_eq!(applied.smallest_cube, 4);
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
    fn the_catalogue_names_every_setting_and_the_sdk_a_property_for_each() {
        let mut ids: Vec<&str> = RENDERER_SETTING_OPTIONS
            .iter()
            .map(|option| option.id)
            .collect();
        ids.sort_unstable();
        let mut settings: Vec<String> = RendererSettingsDescriptor::DEFAULT
            .values()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        settings.sort_unstable();
        assert_eq!(ids, settings);
        let targets =
            include_str!("../../../../csharp/Rusty.Engine/buildTransitive/Rusty.Engine.targets");
        for id in ids {
            let line = format!("Include=\"{id}\" Value=\"$({})\"", property(id));
            assert!(targets.contains(&line), "Rusty.Engine.targets lacks {line}");
        }
    }

    #[test]
    fn a_project_sets_settings_in_its_properties_words() {
        let read = |id: &str, text: &str| {
            RendererSettingsOverrides::from_properties(&BTreeMap::from([(
                id.to_owned(),
                text.to_owned(),
            )]))
            .map(|chosen| chosen.apply(RendererSettingsDescriptor::DEFAULT))
        };
        let defaults = RendererSettingsDescriptor::DEFAULT;
        assert_eq!(
            RendererSettingsOverrides::from_properties(&BTreeMap::new()),
            Ok(RendererSettingsOverrides::default())
        );
        for (id, text, settings) in [
            (
                "shadows",
                "enabled",
                RendererSettingsDescriptor {
                    shadows: true,
                    ..defaults
                },
            ),
            (
                "shadowBudget",
                "24",
                RendererSettingsDescriptor {
                    shadow_budget: Some(24),
                    ..defaults
                },
            ),
            ("shadowBudget", "0", defaults),
            (
                "smallestCube",
                "0",
                RendererSettingsDescriptor {
                    smallest_cube: 0,
                    ..defaults
                },
            ),
            (
                "ambientOcclusion",
                "enabled",
                RendererSettingsDescriptor {
                    ambient_occlusion: AmbientOcclusionMode::ScreenSpace,
                    ..defaults
                },
            ),
            (
                "ambientOcclusionRadius",
                "3",
                RendererSettingsDescriptor {
                    ambient_occlusion_radius: 3.0,
                    ..defaults
                },
            ),
            (
                "renderScale",
                "0.33",
                RendererSettingsDescriptor {
                    render_scale: 0.33,
                    ..defaults
                },
            ),
            (
                "antialiasing",
                "2x",
                RendererSettingsDescriptor {
                    antialiasing: Antialiasing::Msaa2,
                    ..defaults
                },
            ),
        ] {
            assert_eq!(read(id, text), Ok(settings), "{id}={text}");
        }
        for (id, text, error) in [
            (
                "shadows",
                "true",
                "RustyEngineProductSceneShadows must be enabled or disabled, not `true`.",
            ),
            (
                "shadowBudget",
                "many",
                "RustyEngineProductShadowBudget must be a whole number of shadow layers (0 for no limit), not `many`.",
            ),
            (
                "smallestCube",
                "1.5",
                "RustyEngineProductSmallestCube must be a whole number of pixels (0 for every cube), not `1.5`.",
            ),
            (
                "ambientOcclusion",
                "always",
                "RustyEngineProductAmbientOcclusion must be one of disabled, enabled, distanceField, rayTraced, not `always`.",
            ),
            (
                "ambientOcclusionRadius",
                "0",
                "RustyEngineProductAmbientOcclusionRadius must be a number from 0.25 to 2, not `0`.",
            ),
            (
                "renderScale",
                "1.5",
                "RustyEngineProductRenderScale must be a number from 0.33 to 1, not `1.5`.",
            ),
            (
                "splatCardLevelBias",
                "-4",
                "RustyEngineProductSplatCardLevelBias must be a number from -2 to 1, not `-4`.",
            ),
        ] {
            assert_eq!(read(id, text), Err(error.to_owned()), "{id}={text}");
        }
    }

    #[test]
    fn the_store_round_trips_including_a_chosen_no_limit() {
        let mut overrides = RendererSettingsOverrides::default();
        overrides.choose("shadowBudget", &json!("none")).unwrap();
        overrides.choose("vsync", &json!(false)).unwrap();
        let text = serde_json::to_string(&overrides).unwrap();
        assert_eq!(text, r#"{"shadowBudget":null,"vsync":false}"#);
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
        assert_eq!(chosen.antialiasing, Some(Antialiasing::Temporal));
        assert_eq!(chosen.voxel_volumes, Some(false));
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
