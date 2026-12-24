//! Writes a scene snapshot for a renderer whose settings are not those the
//! snapshot was captured with. A snapshot opens only when it holds every
//! renderer setting and no other, so one captured before a setting landed
//! opens on no renderer after it. The copy has the settings that renderer
//! names (`rusty-scene-render --settings`): those the snapshot lacks at their
//! defaults, those the renderer lacks left out, and every other byte of the
//! scene as it was.

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::Command,
};

use product_container::{write, Body, Container, NewEntry};
use serde::Deserialize;
use serde_json::value::RawValue;

/// Settings by name, as they are written.
pub type Settings = BTreeMap<String, Box<RawValue>>;

/// The settings `renderer` has, each at its default.
pub fn settings_of(renderer: &Path) -> Result<Settings, String> {
    let output = Command::new(renderer)
        .arg("--settings")
        .output()
        .map_err(|error| format!("{}: {error}", renderer.display()))?;
    serde_json::from_slice(&output.stdout).map_err(|_| {
        format!(
            "{} --settings names no settings: {}",
            renderer.display(),
            String::from_utf8_lossy(&output.stderr)
                .lines()
                .next()
                .unwrap_or("it printed nothing")
        )
    })
}

/// What a fitted copy differs in, as `name=value`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Fitted {
    /// Settings the snapshot lacked.
    pub added: BTreeSet<String>,
    /// Settings the renderer lacks.
    pub dropped: BTreeSet<String>,
}

/// Where `scene.json` holds settings.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata<'a> {
    #[serde(borrow)]
    options: Block<'a>,
    /// Only the settings a player chose.
    #[serde(borrow)]
    player_settings: &'a RawValue,
}

#[derive(Deserialize)]
struct Block<'a> {
    #[serde(borrow)]
    settings: &'a RawValue,
}

/// Where `call.json` holds the settings a product selected as it ran.
#[derive(Deserialize)]
struct Call<'a> {
    #[serde(borrow)]
    changes: Vec<Change<'a>>,
}

#[derive(Deserialize)]
struct Change<'a> {
    #[serde(borrow, default)]
    frame: Option<Frame<'a>>,
}

#[derive(Deserialize)]
struct Frame<'a> {
    #[serde(borrow)]
    ops: Vec<Op<'a>>,
}

#[derive(Deserialize)]
struct Op<'a> {
    #[serde(borrow, default)]
    environment: Option<Environment<'a>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Environment<'a> {
    #[serde(borrow, default)]
    set_renderer_settings: Option<Block<'a>>,
}

/// Writes `snapshot` at `out`, which may be `snapshot`, for a renderer with
/// the settings `settings` names: as it is and `None` where it holds those.
pub fn fit_at(snapshot: &Path, settings: &Settings, out: &Path) -> Result<Option<Fitted>, String> {
    let fitted = fit(snapshot, settings, out)?;
    if fitted.is_none() {
        copy(snapshot, out)?;
    }
    Ok(fitted)
}

/// Copies `from` to `to`, which appears by rename once complete: the two may
/// be one file, which `fs::copy` would empty.
pub(crate) fn copy(from: &Path, to: &Path) -> Result<(), String> {
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    let pending = to.with_file_name(format!(".{name}.rusty-pending"));
    let result = fs::copy(from, &pending).and_then(|_| fs::rename(&pending, to));
    if result.is_err() {
        let _ = fs::remove_file(&pending);
    }
    result.map_err(|error| format!("{} -> {}: {error}", from.display(), to.display()))
}

/// Writes `snapshot` at `out` with the renderer settings `settings` names.
/// Where it holds those already, writes nothing and returns `None`.
pub fn fit(snapshot: &Path, settings: &Settings, out: &Path) -> Result<Option<Fitted>, String> {
    let at = |error: &dyn std::fmt::Display| format!("{}: {error}", snapshot.display());
    let container = Container::open(snapshot).map_err(|error| at(&error))?;
    let text = |name: &str| {
        let bytes = container.get(name).map_err(|error| at(&error))?;
        String::from_utf8(bytes.into_owned()).map_err(|error| at(&error))
    };
    let (metadata, call) = (text("scene.json")?, text("call.json")?);
    let mut fitted = Fitted::default();
    let fitted_metadata = {
        let found: Metadata = serde_json::from_str(&metadata).map_err(|error| at(&error))?;
        let mut blocks = [
            (found.options.settings, true),
            (found.player_settings, false),
        ];
        blocks.sort_by_key(|(block, _)| block.get().as_ptr() as usize);
        replace(&metadata, blocks, settings, &mut fitted)?
    };
    let fitted_call = {
        let found: Call = serde_json::from_str(&call).map_err(|error| at(&error))?;
        let blocks = found
            .changes
            .iter()
            .filter_map(|change| change.frame.as_ref())
            .flat_map(|frame| &frame.ops)
            .filter_map(|op| op.environment.as_ref()?.set_renderer_settings.as_ref())
            .map(|block| (block.settings, true));
        replace(&call, blocks, settings, &mut fitted)?
    };
    if fitted == Fitted::default() {
        return Ok(None);
    }
    let bodies = container
        .entries()
        .iter()
        .map(|entry| match entry.path.as_str() {
            "scene.json" => Ok(Cow::Borrowed(fitted_metadata.as_bytes())),
            "call.json" => Ok(Cow::Borrowed(fitted_call.as_bytes())),
            _ => container.read(entry),
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| at(&error))?;
    let entries = container
        .entries()
        .iter()
        .zip(&bodies)
        .map(|(entry, body)| NewEntry {
            path: entry.path.clone(),
            bundle: entry.bundle.clone(),
            body: Body::Bytes(body),
        })
        .collect();
    write(out, entries, container.bundles().to_vec(), false).map_err(|error| error.to_string())?;
    Ok(Some(fitted))
}

/// `text` with each of `blocks`, which are parts of it in their order, holding
/// the settings `settings` names: a whole block all of them, any other only
/// those it had.
fn replace<'a>(
    text: &'a str,
    blocks: impl IntoIterator<Item = (&'a RawValue, bool)>,
    settings: &Settings,
    fitted: &mut Fitted,
) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for (block, whole) in blocks {
        let mut held: Settings =
            serde_json::from_str(block.get()).map_err(|error| error.to_string())?;
        held.retain(|name, value| {
            let kept = settings.contains_key(name);
            if !kept {
                fitted.dropped.insert(format!("{name}={value}"));
            }
            kept
        });
        if whole {
            for (name, value) in settings {
                held.entry(name.clone()).or_insert_with(|| {
                    fitted.added.insert(format!("{name}={value}"));
                    value.clone()
                });
            }
        }
        let start = block.get().as_ptr() as usize - text.as_ptr() as usize;
        out.push_str(&text[copied..start]);
        out.push_str(&serde_json::to_string(&held).map_err(|error| error.to_string())?);
        copied = start + block.get().len();
    }
    out.push_str(&text[copied..]);
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const CALL: &str = r#"{"changes":[{"frame":{"ops":[{"createNode":{"at":[0.1,1e-7,3.0]}},{"environment":{"setMoon":{"slot":0,"moon":null}}},{"environment":{"setRendererSettings":{"settings":{"gone":3,"shadows":true}}}}]}},{"presentation":{"ops":[]}}],"state":{"held":true}}"#;

    /// A snapshot captured with the settings `shadows` and `gone`.
    pub(crate) fn snapshot(path: &Path) {
        let metadata = "{\n  \"playerSettings\": {\"gone\": 1},\n  \"options\": {\n    \"defaultWorldLights\": false,\n    \"settings\": {\"shadows\": true, \"gone\": 2}\n  }\n}";
        let entry = |path: &str, body| NewEntry {
            path: path.to_owned(),
            bundle: None,
            body: Body::Bytes(body),
        };
        let entries = vec![
            entry("scene.json", metadata.as_bytes()),
            entry("call.json", CALL.as_bytes()),
            entry("resources/mesh-resource/a", &[7; 100]),
        ];
        write(path, entries, Vec::new(), false).unwrap();
    }

    fn read(path: &Path, name: &str) -> String {
        let bytes = Container::open(path)
            .unwrap()
            .get(name)
            .unwrap()
            .into_owned();
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn a_scene_takes_the_settings_of_the_renderer_that_draws_it_and_stays_as_it_was() {
        let directory = tempfile::tempdir().unwrap();
        let scene = directory.path().join("scene.rscene");
        let copy = directory.path().join("copy.rscene");
        snapshot(&scene);
        let newer: Settings =
            serde_json::from_str(r#"{"madeUp":{"levels":0.1},"shadows":false}"#).unwrap();
        let fitted = fit(&scene, &newer, &copy).unwrap().unwrap();
        assert_eq!(fitted.added, [r#"madeUp={"levels":0.1}"#.to_owned()].into());
        assert_eq!(
            fitted.dropped,
            ["gone=1", "gone=2", "gone=3"].map(str::to_owned).into()
        );
        let settings = r#"{"madeUp":{"levels":0.1},"shadows":true}"#;
        assert_eq!(
            read(&copy, "call.json"),
            CALL.replace(r#"{"gone":3,"shadows":true}"#, settings)
        );
        assert_eq!(
            read(&copy, "scene.json"),
            read(&scene, "scene.json")
                .replace(r#"{"shadows": true, "gone": 2}"#, settings)
                .replace(r#"{"gone": 1}"#, "{}")
        );
        assert_eq!(
            read(&copy, "resources/mesh-resource/a").as_bytes(),
            [7; 100]
        );
        // It holds them now, so nothing is written.
        assert_eq!(fit(&copy, &newer, &scene), Ok(None));
        assert_eq!(read(&scene, "call.json"), CALL);
    }
    #[test]
    fn a_scene_fitted_where_it_is_stays_a_scene_however_often() {
        let directory = tempfile::tempdir().unwrap();
        let scene = directory.path().join("scene.rscene");
        snapshot(&scene);
        let newer: Settings = serde_json::from_str(r#"{"madeUp":7,"shadows":false}"#).unwrap();
        assert!(fit_at(&scene, &newer, &scene).unwrap().is_some());
        let fitted = fs::read(&scene).unwrap();
        assert_eq!(fit_at(&scene, &newer, &scene), Ok(None));
        assert_eq!(fs::read(&scene).unwrap(), fitted);
        // Elsewhere it is copied.
        let copy = directory.path().join("copy.rscene");
        assert_eq!(fit_at(&scene, &newer, &copy), Ok(None));
        assert_eq!(fs::read(&copy).unwrap(), fitted);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 2);
    }
}
