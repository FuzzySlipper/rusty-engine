//! The player's video options (docs/lighting-and-sky.md, "Video options"):
//! the renderer settings catalogue with the values in effect, served to the
//! Engine's options panel, and the player's choices, applied to the renderer
//! over every product request and stored for the install under the
//! persistence root.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use product_host::ProductHostVideoOptionsRequest;
use render_model::{
    renderer_setting_value, RendererSettingsDescriptor, RendererSettingsOverrides,
    RENDERER_SETTING_OPTIONS, RENDERER_SETTING_PRESETS,
};
use render_wgpu::{RendererSettingsReadout, SceneDriver, SettingRefusal};
use serde_json::{json, Value};

/// The store's file under the persistence root.
pub(crate) const VIDEO_OPTIONS_FILE: &str = "engine-video-options.json";
/// The store's format.
const STORE_VERSION: u64 = 1;

/// The player's choices and where they are kept.
pub(crate) struct VideoOptions {
    file: Option<PathBuf>,
    choices: Mutex<RendererSettingsOverrides>,
    /// The world streams to a browser page: there is no display whose
    /// refresh vsync could wait for.
    streamed: bool,
}

impl VideoOptions {
    /// The choices stored under `persistence_root`, or none; a store that
    /// cannot be read, or holds a choice that is not a valid renderer
    /// setting, is reported and ignored, so a damaged file never stops a game from
    /// starting. The renderer takes the choices as they come from here and
    /// from `answer`, without checking them again.
    pub(crate) fn open(persistence_root: Option<&Path>, streamed: bool) -> Self {
        let file = persistence_root.map(|root| root.join(VIDEO_OPTIONS_FILE));
        let choices = file
            .as_deref()
            .and_then(|path| match read_store(path) {
                Ok(choices) => choices,
                Err(error) => {
                    eprintln!("rusty-product-host: video options: {error}; starting from the game's settings");
                    None
                }
            })
            .unwrap_or_default();
        Self {
            file,
            choices: Mutex::new(choices),
            streamed,
        }
    }

    pub(crate) fn choices(&self) -> RendererSettingsOverrides {
        *self
            .choices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Answers the panel: the catalogue, or a change applied to `driver`,
    /// stored, then the catalogue as it now is.
    pub(crate) fn answer(
        &self,
        driver: &SceneDriver,
        request: ProductHostVideoOptionsRequest,
    ) -> Result<Value, String> {
        if let ProductHostVideoOptionsRequest::Change(change) = request {
            let mut choices = self
                .choices
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut next = *choices;
            apply_change(&mut next, &change)?;
            let readout = driver.settings_readout();
            if !next.apply(readout.product).valid() {
                return Err("those choices together are not a valid renderer setting".to_owned());
            }
            if let Some(file) = &self.file {
                write_store(file, &next)?;
            }
            *choices = next;
            drop(choices);
            driver.set_player_settings(next);
        }
        Ok(self.catalogue(&driver.settings_readout()))
    }

    /// Every option with its value in effect, what was asked, the game's own
    /// value, whether the player chose it, what the device refused and what
    /// waits for a restart.
    pub(crate) fn catalogue(&self, readout: &RendererSettingsReadout) -> Value {
        let options: Vec<Value> = RENDERER_SETTING_OPTIONS
            .iter()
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
                    let (refused, pending) = refusal(readout, option.id, self.streamed);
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
    streamed: bool,
) -> (Option<&'static str>, Option<&'static str>) {
    if id == "vsync" && streamed {
        return (
            Some("The game is streamed to a browser page, which paces its own frames."),
            None,
        );
    }
    if id == "windowMode" && streamed {
        return (
            Some("The game is streamed to a browser page, which has no window of its own."),
            None,
        );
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
        .unwrap_or_default();
    choices.apply(*settings)
}

fn read_store(path: &Path) -> Result<Option<RendererSettingsOverrides>, String> {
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
    let choices: RendererSettingsOverrides = serde_json::from_value(value["choices"].clone())
        .map_err(|error| format!("{}: {error}", path.display()))?;
    // Each choice replaces its whole setting, so over any valid request the
    // choices are valid exactly when they are over the default one.
    if !choices.apply(RendererSettingsDescriptor::DEFAULT).valid() {
        return Err(format!(
            "{}: a choice is not a valid renderer setting",
            path.display()
        ));
    }
    Ok(Some(choices))
}

/// Written beside and renamed over, so a crash never leaves half a store.
fn write_store(path: &Path, choices: &RendererSettingsOverrides) -> Result<(), String> {
    let text = serde_json::to_string_pretty(&json!({
        "version": STORE_VERSION,
        "choices": choices,
    }))
    .map_err(|error| error.to_string())?;
    let partial = path.with_extension("json.partial");
    fs::write(&partial, text).map_err(|error| format!("{}: {error}", partial.display()))?;
    fs::rename(&partial, path).map_err(|error| format!("{}: {error}", path.display()))
}

/// Serves the panel from `driver` with the choices stored under
/// `persistence_root`, applying them now.
pub(crate) fn install(
    host: &product_host::ProductHostVideoOptions,
    driver: Arc<SceneDriver>,
    persistence_root: Option<&Path>,
    streamed: bool,
) {
    let options = VideoOptions::open(persistence_root, streamed);
    let choices = options.choices();
    if !choices.is_empty() {
        driver.set_player_settings(choices);
    }
    host.set_handler(move |request| options.answer(&driver, request));
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(choices.antialiasing, Some(render_model::Antialiasing::Off));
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
        write_store(&path, &choices).unwrap();
        assert_eq!(read_store(&path).unwrap(), Some(choices));
        assert_eq!(VideoOptions::open(Some(&root), false).choices(), choices);
        fs::write(
            &path,
            "{\"version\":1,\"choices\":{\"antialiasing\":\"lots\"}}",
        )
        .unwrap();
        assert!(read_store(&path).is_err());
        assert!(VideoOptions::open(Some(&root), false).choices().is_empty());
        assert_eq!(read_store(&root.join("absent.json")).unwrap(), None);
        // A number past f32 reads as infinity: the store is refused whole.
        for choices in [
            "{\"renderScale\":1e39}",
            "{\"renderScale\":0.25,\"vsync\":false}",
            "{\"ambientOcclusionStrength\":-1e39}",
            "{\"ambientOcclusionRadius\":0}",
        ] {
            fs::write(&path, format!("{{\"version\":1,\"choices\":{choices}}}")).unwrap();
            let error = read_store(&path).unwrap_err();
            assert!(
                error.contains("not a valid renderer setting"),
                "{choices}: {error}"
            );
            assert!(VideoOptions::open(Some(&root), false).choices().is_empty());
        }
        // A sample count antialiasing does not name is refused as it reads.
        fs::write(&path, "{\"version\":1,\"choices\":{\"antialiasing\":3}}").unwrap();
        assert!(read_store(&path).unwrap_err().contains("antialiasing 3"));
        assert!(VideoOptions::open(Some(&root), false).choices().is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_catalogue_names_values_choices_and_refusals() {
        let options = VideoOptions::open(None, true);
        let product = render_model::RendererSettingsDescriptor::DEFAULT;
        let mut player = RendererSettingsOverrides::default();
        player.choose("antialiasing", &json!("off")).unwrap();
        let requested = player.apply(product);
        let readout = RendererSettingsReadout {
            requested,
            product,
            player,
            effective: requested,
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
            global_illumination: None,
            anisotropic_filtering: None,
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
        assert_eq!(entry("antialiasing")["value"], "off");
        assert_eq!(entry("antialiasing")["gameDefault"], "4x");
        assert_eq!(entry("antialiasing")["chosen"], true);
        assert_eq!(entry("renderScale")["chosen"], false);
        assert!(entry("clusteredLighting")["refused"].is_string());
        assert!(
            entry("vsync")["refused"].is_string(),
            "streamed output has no display"
        );
        assert_eq!(catalogue["presets"][0]["id"], "low");
    }

    #[test]
    fn a_ray_traced_choice_waits_for_a_restart_only_on_a_gpu_that_traces_rays() {
        let options = VideoOptions::open(None, false);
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
            global_illumination: Some(SettingRefusal::NoRayQueries),
            anisotropic_filtering: None,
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
