//! The player's video options (docs/renderer-settings.md, "Video options"):
//! the renderer settings catalogue with the values in effect, for the
//! Engine's options panel, and the player's choices, stored for the install
//! under the persistence root. The host carries both between the panel and
//! its renderer, which applies the choices over every product request.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

use csharp_engine_abi::{NativeRendererSettingRefusal, NativeRendererSettingsReadout};
use csharp_engine_services::renderer_settings_request;
use render_model::{
    renderer_setting_kind, renderer_setting_value, RendererSettingsDescriptor,
    RendererSettingsOverrides, RendererSettingsReadout, SceneKinds, SettingRefusal,
    RENDERER_SETTING_OPTIONS, RENDERER_SETTING_PRESETS,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// The store's file under the persistence root.
const VIDEO_OPTIONS_FILE: &str = "engine-video-options.json";
/// The store's format.
const STORE_VERSION: u64 = 1;

/// Where a host shows the world, for the settings that are the display's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Display {
    /// The host's own window.
    Window,
    /// A browser page it streams frames to: there is no display whose
    /// refresh vsync could wait for, and no window.
    Stream,
    /// The browser page the host itself runs in: the renderer presents to
    /// the page's canvas, and there is no window.
    Page,
}

/// The renderer's settings as `RendererSettings.Read` returns them: the
/// product's own request, without the player's choices, so a product that
/// edits it and sets it again keeps its values its own; the settings in
/// effect, the player's choices among them; and what the device refused. A
/// stream has no display to synchronise with, and only a window has a window
/// mode, so the others refuse those.
pub fn native_settings_readout(
    readout: &RendererSettingsReadout,
    display: Display,
) -> NativeRendererSettingsReadout {
    let refusal = |refusal: Option<SettingRefusal>| match refusal {
        None => NativeRendererSettingRefusal::None,
        Some(SettingRefusal::NoComputeShaders) => NativeRendererSettingRefusal::NoComputeShaders,
        Some(SettingRefusal::NoIndirectDraws) => NativeRendererSettingRefusal::NoIndirectDraws,
        Some(SettingRefusal::UnsupportedSampleCount) => {
            NativeRendererSettingRefusal::UnsupportedSampleCount
        }
        Some(SettingRefusal::VsyncOnly) => NativeRendererSettingRefusal::VsyncOnly,
        Some(SettingRefusal::SoftwareAdapter) => NativeRendererSettingRefusal::SoftwareAdapter,
        Some(SettingRefusal::TooFewTextureBindings) => {
            NativeRendererSettingRefusal::TooFewTextureBindings
        }
        Some(SettingRefusal::NotBuilt) => NativeRendererSettingRefusal::NotBuilt,
        Some(SettingRefusal::UnsupportedAdapter) => {
            NativeRendererSettingRefusal::UnsupportedAdapter
        }
        Some(SettingRefusal::InitializationFailed) => {
            NativeRendererSettingRefusal::InitializationFailed
        }
        Some(SettingRefusal::NoRayQueries) => NativeRendererSettingRefusal::NoRayQueries,
        Some(SettingRefusal::NeedsDlss) => NativeRendererSettingRefusal::NeedsDlss,
        Some(SettingRefusal::NoHalfFloats) => NativeRendererSettingRefusal::NoHalfFloats,
    };
    let mut effective = readout.effective;
    let vsync_refusal = if display == Display::Stream && readout.requested.vsync {
        effective.vsync = false;
        NativeRendererSettingRefusal::NoDisplay
    } else {
        refusal(readout.vsync)
    };
    NativeRendererSettingsReadout {
        requested: renderer_settings_request(&readout.product),
        effective: renderer_settings_request(&effective),
        ambient_occlusion_refusal: refusal(readout.ambient_occlusion),
        antialiasing_refusal: refusal(readout.antialiasing),
        vsync_refusal,
        window_mode_refusal: match display {
            Display::Window => NativeRendererSettingRefusal::None,
            Display::Stream | Display::Page => NativeRendererSettingRefusal::NoDisplay,
        },
        clustered_lighting_refusal: refusal(readout.clustered_lighting),
        gpu_culling_refusal: refusal(readout.gpu_culling),
        occlusion_culling_refusal: refusal(readout.occlusion_culling),
        volumetric_fog_refusal: refusal(readout.volumetric_fog),
        volumetric_clouds_refusal: refusal(readout.volumetric_clouds),
        screen_reflections_refusal: refusal(readout.screen_reflections),
        ray_traced_shadows_refusal: refusal(readout.ray_traced_shadows),
        global_illumination_refusal: refusal(readout.global_illumination),
        ray_traced_direct_light_refusal: refusal(readout.ray_traced_direct_light),
        ray_traced_reflections_refusal: refusal(readout.ray_traced_reflections),
        voxel_volumes_refusal: refusal(readout.voxel_volumes),
        voxel_volume_shaders_refusal: refusal(readout.voxel_volume_shaders),
        garment_solving_refusal: refusal(readout.garment_solving),
        ocean_refusal: refusal(readout.ocean),
    }
}

/// The player's choices and where they are kept.
pub struct VideoOptions {
    file: Option<PathBuf>,
    kept: Mutex<Kept>,
    display: Display,
}

/// What the store holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
struct Kept {
    choices: RendererSettingsOverrides,
    /// What the game's scenes have held, now or before, so that the options
    /// about it are there on a title screen that draws none of it.
    #[serde(default)]
    drawn: SceneKinds,
}

impl VideoOptions {
    /// The choices stored under `persistence_root`, or none; a store that
    /// cannot be read as choices is reported and ignored, so a damaged file
    /// never stops a game from starting. The renderer takes the choices as
    /// they come from here and from `change`, without checking them again:
    /// the Engine wrote the store, and the renderer draws a render scale
    /// clamped to its range.
    pub fn open(persistence_root: Option<&Path>, display: Display) -> Self {
        let file = persistence_root.map(|root| root.join(VIDEO_OPTIONS_FILE));
        let kept = file
            .as_deref()
            .and_then(|path| match read_store(path) {
                Ok(kept) => kept,
                Err(error) => {
                    eprintln!("rusty-product-host: video options: {error}; starting from the game's settings");
                    None
                }
            })
            .unwrap_or_default();
        Self {
            file,
            kept: Mutex::new(kept),
            display,
        }
    }

    /// The choices as they were stored, where nothing more can be: a change
    /// lasts for the session, and the catalogue says so.
    pub fn for_session(self) -> Self {
        Self { file: None, ..self }
    }

    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn choices(&self) -> RendererSettingsOverrides {
        self.kept().choices
    }

    /// Takes the player's window-mode choice from the renderer's (`player`),
    /// where the desktop window makes it when it shows a mode by itself
    /// (render-wgpu `Renderer::adopt_window_mode`), so the next change keeps
    /// and stores it.
    pub fn follow_window(&self, player: &RendererSettingsOverrides) {
        self.kept().choices.window_mode = player.window_mode;
    }

    /// Remembers what the renderer has drawn, for the menu of a later start.
    pub fn follow_scene(&self, drawn: SceneKinds) {
        let mut kept = self.kept();
        let all = kept.drawn.with(drawn);
        if all == kept.drawn {
            return;
        }
        kept.drawn = all;
        if let Some(Err(error)) = self.file.as_ref().map(|file| write_store(file, &kept)) {
            eprintln!("rusty-product-host: video options: what was drawn is not kept: {error}");
        }
    }

    /// Takes the panel's change and stores it. The answer is every choice as
    /// it now stands, for the host to give its renderer.
    pub fn change(&self, change: &Value) -> Result<RendererSettingsOverrides, String> {
        let mut kept = self.kept();
        let mut next = *kept;
        apply_change(&mut next.choices, change)?;
        if let Some(file) = &self.file {
            write_store(file, &next)?;
        }
        *kept = next;
        Ok(next.choices)
    }

    /// Every option with its value in effect, what was asked, the game's own
    /// value, whether the player chose it, what the device refused and what
    /// waits for a restart. One about something the game has never drawn is
    /// left out.
    pub fn catalogue(&self, readout: &RendererSettingsReadout) -> Value {
        self.follow_scene(readout.drawn);
        let drawn = self.kept().drawn;
        let options: Vec<Value> = RENDERER_SETTING_OPTIONS
            .iter()
            .filter(|option| renderer_setting_kind(option.id).is_none_or(|kind| drawn.has(kind)))
            .map(|option| {
                let mut entry = serde_json::to_value(option).unwrap_or(Value::Null);
                if let Some(object) = entry.as_object_mut() {
                    object.insert(
                        "value".to_owned(),
                        renderer_setting_value(&readout.effective, option.id)
                            .unwrap_or(Value::Null),
                    );
                    object.insert(
                        "requested".to_owned(),
                        renderer_setting_value(&readout.requested, option.id)
                            .unwrap_or(Value::Null),
                    );
                    object.insert(
                        "gameDefault".to_owned(),
                        renderer_setting_value(&readout.product, option.id).unwrap_or(Value::Null),
                    );
                    object.insert(
                        "chosen".to_owned(),
                        Value::from(readout.player.chosen(option.id)),
                    );
                    let (refused, pending) = refusal(readout, option.id, self.display);
                    object.insert(
                        "refused".to_owned(),
                        refused.map_or(Value::Null, Value::from),
                    );
                    object.insert(
                        "pending".to_owned(),
                        pending.map_or(Value::Null, Value::from),
                    );
                }
                entry
            })
            .collect();
        json!({
            "version": STORE_VERSION,
            "stored": self.file.is_some(),
            "presets": RENDERER_SETTING_PRESETS,
            "options": options,
        })
    }
}

/// Why the device does not draw option `id` as asked, or that it draws
/// after a restart, in words for the panel: a ray-traced setting chosen on
/// a GPU that traces rays, whose device was made without ray queries.
fn refusal(
    readout: &RendererSettingsReadout,
    id: &str,
    display: Display,
) -> (Option<&'static str>, Option<&'static str>) {
    let no_display = match (id, display) {
        ("vsync", Display::Stream) => {
            Some("The game is streamed to a browser page, which paces its own frames.")
        }
        ("windowMode", Display::Stream) => {
            Some("The game is streamed to a browser page, which has no window of its own.")
        }
        ("windowMode", Display::Page) => {
            Some("The game runs in a browser page, which has no window of its own.")
        }
        _ => None,
    };
    if no_display.is_some() {
        return (no_display, None);
    }
    match device_refusal(readout, id) {
        Some(SettingRefusal::NoRayQueries) if readout.ray_queries_after_restart => {
            (None, Some("Takes effect when the game restarts."))
        }
        refused => (refused.map(refusal_words), None),
    }
}

fn device_refusal(readout: &RendererSettingsReadout, id: &str) -> Option<SettingRefusal> {
    match id {
        "ambientOcclusion" => readout.ambient_occlusion,
        "antialiasing" => readout.antialiasing,
        "vsync" => readout.vsync,
        "clusteredLighting" => readout.clustered_lighting,
        "gpuCulling" => readout.gpu_culling,
        "occlusionCulling" => readout.occlusion_culling,
        "volumetricFog" => readout.volumetric_fog,
        "volumetricClouds" => readout.volumetric_clouds,
        "screenReflections" => readout.screen_reflections,
        "rayTracedShadows" => readout.ray_traced_shadows,
        "globalIllumination" => readout.global_illumination,
        "rayTracedDirectLight" => readout.ray_traced_direct_light,
        "rayTracedReflections" => readout.ray_traced_reflections,
        "voxelVolumes" => readout.voxel_volumes,
        "garmentSolving" => readout.garment_solving,
        _ => None,
    }
}

fn refusal_words(refused: SettingRefusal) -> &'static str {
    match refused {
        SettingRefusal::NoComputeShaders => "This graphics device has no compute shaders.",
        SettingRefusal::NoIndirectDraws => {
            "This graphics device cannot draw from GPU-written lists."
        }
        SettingRefusal::UnsupportedSampleCount => {
            "This graphics device cannot use that many samples."
        }
        SettingRefusal::VsyncOnly => "This display only presents in step with its refresh.",
        SettingRefusal::SoftwareAdapter => {
            "This is a software graphics adapter, which draws without it."
        }
        SettingRefusal::TooFewTextureBindings => {
            "This graphics device binds too few textures at once for it."
        }
        SettingRefusal::NotBuilt => "This build of the game does not include it.",
        SettingRefusal::UnsupportedAdapter => "This graphics device cannot run it.",
        SettingRefusal::InitializationFailed => "It failed to start on this graphics device.",
        SettingRefusal::NoRayQueries => "This graphics device cannot trace rays.",
        SettingRefusal::NeedsDlss => "It needs DLSS antialiasing.",
        SettingRefusal::NoHalfFloats => {
            "This graphics device has no 16-bit floating-point shaders."
        }
    }
}

/// `{"choose": {"id", "value"}}`, `{"forget": id}`, `{"forget": null}` (every
/// choice) or `{"preset": id}`.
fn apply_change(choices: &mut RendererSettingsOverrides, change: &Value) -> Result<(), String> {
    let object = change
        .as_object()
        .filter(|object| object.len() == 1)
        .ok_or("a change is one of {choose}, {forget} or {preset}")?;
    let (verb, argument) = object.iter().next().ok_or("an empty change")?;
    match verb.as_str() {
        "choose" => {
            let id = argument["id"].as_str().ok_or("choose needs an id")?;
            choices.choose(id, &argument["value"])
        }
        "forget" => match argument {
            Value::Null => {
                *choices = RendererSettingsOverrides::default();
                Ok(())
            }
            Value::String(id) => choices.forget(id),
            _ => Err("forget takes an option id, or null for every choice".to_owned()),
        },
        "preset" => {
            let id = argument.as_str().ok_or("preset takes a preset id")?;
            let preset =
                RendererSettingsOverrides::preset(id).ok_or_else(|| format!("no preset {id}"))?;
            *choices = choices.with(&preset);
            Ok(())
        }
        other => Err(format!("no change {other}")),
    }
}

/// `settings` with the player's choices stored under `persistence_root`
/// over them: what the renderer starts with, which decides whether its
/// device asks for ray queries (`RendererSettingsDescriptor::ray_traced`).
pub fn startup_settings(
    settings: &RendererSettingsDescriptor,
    persistence_root: Option<&Path>,
) -> RendererSettingsDescriptor {
    let choices = persistence_root
        .and_then(|root| read_store(&root.join(VIDEO_OPTIONS_FILE)).ok().flatten())
        .unwrap_or_default()
        .choices;
    choices.apply(*settings)
}

fn read_store(path: &Path) -> Result<Option<Kept>, String> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let value: Value =
        serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    if value["version"].as_u64() != Some(STORE_VERSION) {
        return Err(format!(
            "{}: not a version {STORE_VERSION} store",
            path.display()
        ));
    }
    let kept = Kept::deserialize(&value).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(Some(kept))
}

/// Written beside and renamed over, so a crash never leaves half a store.
fn write_store(path: &Path, kept: &Kept) -> Result<(), String> {
    let text = serde_json::to_string_pretty(&json!({
        "version": STORE_VERSION,
        "choices": kept.choices,
        "drawn": kept.drawn,
    }))
    .map_err(|error| error.to_string())?;
    if let Some(folder) = path.parent() {
        // A game nobody has saved in yet has no folder.
        fs::create_dir_all(folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    }
    let partial = path.with_extension("json.partial");
    fs::write(&partial, text).map_err(|error| format!("{}: {error}", partial.display()))?;
    fs::rename(&partial, path).map_err(|error| format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use render_model::SceneKind;

    fn temporary_root(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("rusty-video-options-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn changes_choose_forget_and_lay_presets_over_other_choices() {
        let mut choices = RendererSettingsOverrides::default();
        apply_change(
            &mut choices,
            &json!({"choose": {"id": "vsync", "value": false}}),
        )
        .unwrap();
        apply_change(&mut choices, &json!({"preset": "low"})).unwrap();
        assert_eq!(choices.vsync, Some(false));
        assert_eq!(
            choices.antialiasing,
            Some(render_model::Antialiasing::Temporal)
        );
        apply_change(&mut choices, &json!({"forget": "vsync"})).unwrap();
        assert_eq!(choices.vsync, None);
        apply_change(&mut choices, &json!({"forget": null})).unwrap();
        assert!(choices.is_empty());
        assert!(apply_change(&mut choices, &json!({"preset": "max"})).is_err());
        assert!(apply_change(
            &mut choices,
            &json!({"choose": {"id": "bloom", "value": 1}})
        )
        .is_err());
        assert!(apply_change(&mut choices, &json!({"choose": {}, "preset": "low"})).is_err());
    }

    #[test]
    fn the_store_round_trips_and_a_damaged_one_is_ignored() {
        let root = temporary_root("store");
        let path = root.join(VIDEO_OPTIONS_FILE);
        let mut choices = RendererSettingsOverrides::default();
        choices.choose("antialiasing", &json!("2x")).unwrap();
        let kept = Kept {
            choices,
            drawn: SceneKinds::from(vec![SceneKind::Fog]),
        };
        write_store(&path, &kept).unwrap();
        assert_eq!(read_store(&path).unwrap(), Some(kept));
        assert_eq!(
            VideoOptions::open(Some(&root), Display::Window).choices(),
            choices
        );
        fs::write(
            &path,
            "{\"version\":1,\"choices\":{\"antialiasing\":\"lots\"}}",
        )
        .unwrap();
        assert!(read_store(&path).is_err());
        assert!(VideoOptions::open(Some(&root), Display::Window)
            .choices()
            .is_empty());
        assert_eq!(read_store(&root.join("absent.json")).unwrap(), None);
        // The Engine wrote the store, so its numbers are read as they are:
        // the renderer draws a render scale clamped to its range.
        fs::write(
            &path,
            "{\"version\":1,\"choices\":{\"renderScale\":0.25,\"vsync\":false}}",
        )
        .unwrap();
        let read = read_store(&path).unwrap().unwrap().choices;
        assert_eq!(read.render_scale, Some(0.25));
        assert_eq!(read.vsync, Some(false));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_session_whose_choices_cannot_be_stored_starts_from_those_that_were() {
        let root = temporary_root("session");
        let stored = VideoOptions::open(Some(&root), Display::Page);
        let off = json!({"choose": {"id": "antialiasing", "value": "off"}});
        let kept = stored.change(&off).unwrap();
        let options = VideoOptions::open(Some(&root), Display::Page).for_session();
        assert_eq!(options.choices(), kept);
        options.change(&json!({"forget": null})).unwrap();
        assert!(options.choices().is_empty());
        assert_eq!(
            read_store(&root.join(VIDEO_OPTIONS_FILE))
                .unwrap()
                .map(|kept| kept.choices),
            Some(kept)
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_window_mode_the_window_chose_is_kept_and_stored_by_the_next_change() {
        let root = temporary_root("window");
        let options = VideoOptions::open(Some(&root), Display::Window);
        // The player maximized the window through the window manager: the
        // renderer holds it as their choice.
        let mut renderer = RendererSettingsOverrides::default();
        renderer.choose("windowMode", &json!("maximized")).unwrap();
        options.follow_window(&renderer);
        let off = json!({"choose": {"id": "antialiasing", "value": "off"}});
        let changed = options.change(&off).unwrap();
        assert_eq!(
            changed.window_mode,
            Some(render_model::WindowMode::Maximized)
        );
        assert_eq!(
            read_store(&root.join(VIDEO_OPTIONS_FILE))
                .unwrap()
                .map(|kept| kept.choices),
            Some(changed)
        );
        // "Game default" forgets it.
        let forgot = options.change(&json!({"forget": "windowMode"})).unwrap();
        assert_eq!(forgot.window_mode, None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_catalogue_names_values_choices_and_refusals() {
        let options = VideoOptions::open(None, Display::Stream);
        let product = render_model::RendererSettingsDescriptor::DEFAULT;
        let mut player = RendererSettingsOverrides::default();
        player.choose("antialiasing", &json!("off")).unwrap();
        let requested = player.apply(product);
        let readout = RendererSettingsReadout {
            requested,
            product,
            player,
            effective: requested,
            drawn: SceneKinds::default(),
            ambient_occlusion: None,
            antialiasing: None,
            vsync: None,
            clustered_lighting: Some(SettingRefusal::NoComputeShaders),
            gpu_culling: None,
            occlusion_culling: None,
            volumetric_fog: None,
            volumetric_clouds: None,
            screen_reflections: None,
            ray_traced_shadows: None,
            ray_traced_direct_light: None,
            ray_traced_reflections: None,
            global_illumination: None,
            garment_solving: None,
            anisotropic_filtering: None,
            voxel_volumes: None,
            voxel_volume_shaders: None,
            ocean: None,
            fog_field_readback: None,
            ray_queries_after_restart: false,
        };
        let catalogue = options.catalogue(&readout);
        assert_eq!(catalogue["stored"], false);
        let entry = |id: &str| {
            catalogue["options"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["id"] == id)
                .unwrap()
                .clone()
        };
        // It is asked about what the game has drawn, now or before.
        let about_fog = |catalogue: &Value| {
            let options = catalogue["options"].as_array().unwrap();
            options.iter().any(|entry| entry["id"] == "volumetricFog")
        };
        assert!(!about_fog(&catalogue));
        let mut foggy = readout;
        foggy.drawn.add(SceneKind::Fog);
        assert!(about_fog(&options.catalogue(&foggy)));
        assert!(about_fog(&options.catalogue(&readout)));

        assert_eq!(entry("antialiasing")["value"], "off");
        assert_eq!(entry("antialiasing")["gameDefault"], "4x");
        assert_eq!(entry("antialiasing")["chosen"], true);
        assert_eq!(entry("renderScale")["chosen"], false);
        assert!(entry("clusteredLighting")["refused"].is_string());
        assert!(
            entry("vsync")["refused"].is_string(),
            "streamed output has no display"
        );
        assert_eq!(
            entry("windowMode")["refused"],
            "The game is streamed to a browser page, which has no window of its own."
        );
        // A page that hosts the game has no window either; its canvas
        // presents as the renderer says.
        let page = VideoOptions::open(None, Display::Page).catalogue(&readout);
        let entry = |id: &str| {
            page["options"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["id"] == id)
                .unwrap()
                .clone()
        };
        assert_eq!(entry("vsync")["refused"], Value::Null);
        assert_eq!(
            entry("windowMode")["refused"],
            "The game runs in a browser page, which has no window of its own."
        );
        assert_eq!(catalogue["presets"][0]["id"], "low");
    }

    /// A game that edits its settings from `Read().Requested` and sets them
    /// again keeps its own values: the player's choice of antialiasing over
    /// the manifest's 4x stays the player's, and "Game default" returns to
    /// 4x.
    #[test]
    fn a_game_that_edits_its_settings_keeps_its_own_values_under_the_players() {
        let options = VideoOptions::open(None, Display::Window);
        options
            .change(&json!({"choose": {"id": "antialiasing", "value": "off"}}))
            .unwrap();
        let player = options.choices();
        // The renderer applies the player's choices over every request.
        let readout = |product: render_model::RendererSettingsDescriptor| {
            let requested = player.apply(product);
            RendererSettingsReadout {
                requested,
                product,
                player,
                effective: requested,
                drawn: SceneKinds::default(),
                ambient_occlusion: None,
                antialiasing: None,
                vsync: None,
                clustered_lighting: None,
                gpu_culling: None,
                occlusion_culling: None,
                volumetric_fog: None,
                volumetric_clouds: None,
                screen_reflections: None,
                ray_traced_shadows: None,
                ray_traced_direct_light: None,
                ray_traced_reflections: None,
                global_illumination: None,
                garment_solving: None,
                anisotropic_filtering: None,
                voxel_volumes: None,
                voxel_volume_shaders: None,
                ocean: None,
                fog_field_readback: None,
                ray_queries_after_restart: false,
            }
        };
        let manifest = render_model::RendererSettingsDescriptor::DEFAULT;
        let read = native_settings_readout(&readout(manifest), Display::Window);
        assert_eq!(
            read.requested.antialiasing,
            csharp_engine_abi::NativeAntialiasing::Msaa4
        );
        assert_eq!(
            read.effective.antialiasing,
            csharp_engine_abi::NativeAntialiasing::Off
        );
        // `Set(Read().Requested with { Shadows = false })`.
        let mut edited = read.requested;
        edited.shadows = false;
        let set = csharp_engine_services::renderer_settings_descriptor(&edited);
        let catalogue = options.catalogue(&readout(set));
        let entry = |id: &str| {
            catalogue["options"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["id"] == id)
                .unwrap()
                .clone()
        };
        assert_eq!(entry("antialiasing")["gameDefault"], "4x");
        assert_eq!(entry("antialiasing")["value"], "off");
        assert_eq!(entry("shadows")["gameDefault"], false);
        // "Game default" forgets the choice and draws the game's 4x again.
        options.change(&json!({"forget": "antialiasing"})).unwrap();
        assert_eq!(
            options.choices().apply(set).antialiasing,
            manifest.antialiasing
        );
    }

    #[test]
    fn a_ray_traced_choice_waits_for_a_restart_only_on_a_gpu_that_traces_rays() {
        let options = VideoOptions::open(None, Display::Window);
        let product = render_model::RendererSettingsDescriptor::DEFAULT;
        let mut player = RendererSettingsOverrides::default();
        player.choose("rayTracedShadows", &json!(true)).unwrap();
        player
            .choose("globalIllumination", &json!("rayTraced"))
            .unwrap();
        player
            .choose("ambientOcclusion", &json!("rayTraced"))
            .unwrap();
        let requested = player.apply(product);
        let readout = |after_restart| RendererSettingsReadout {
            requested,
            product,
            player,
            effective: product,
            drawn: SceneKinds::default(),
            ambient_occlusion: Some(SettingRefusal::NoRayQueries),
            antialiasing: None,
            vsync: None,
            clustered_lighting: None,
            gpu_culling: None,
            occlusion_culling: None,
            volumetric_fog: None,
            volumetric_clouds: None,
            screen_reflections: None,
            ray_traced_shadows: Some(SettingRefusal::NoRayQueries),
            ray_traced_direct_light: Some(SettingRefusal::NoRayQueries),
            ray_traced_reflections: Some(SettingRefusal::NoRayQueries),
            global_illumination: Some(SettingRefusal::NoRayQueries),
            garment_solving: None,
            anisotropic_filtering: None,
            voxel_volumes: None,
            voxel_volume_shaders: None,
            ocean: None,
            fog_field_readback: None,
            ray_queries_after_restart: after_restart,
        };
        let entry = |catalogue: &Value, id: &str| {
            catalogue["options"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["id"] == id)
                .unwrap()
                .clone()
        };
        let waiting = options.catalogue(&readout(true));
        let unable = options.catalogue(&readout(false));
        for id in ["rayTracedShadows", "globalIllumination", "ambientOcclusion"] {
            assert_eq!(entry(&waiting, id)["refused"], Value::Null, "{id}");
            assert_eq!(
                entry(&waiting, id)["pending"],
                "Takes effect when the game restarts.",
                "{id}"
            );
            assert_eq!(
                entry(&unable, id)["refused"],
                "This graphics device cannot trace rays.",
                "{id}"
            );
            assert_eq!(entry(&unable, id)["pending"], Value::Null, "{id}");
        }
        assert_eq!(entry(&waiting, "vsync")["pending"], Value::Null);
    }
}
