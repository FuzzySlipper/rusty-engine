//! What the player chose, and the file it is kept in:
//! `engine-player-options.json` under the persistence root. It holds only
//! what the player changed. A name nobody declares now stays in it: the next
//! game started here, or the next version, may.

use super::keys::{KeptAction, KeptActions};
use super::parts::Part;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

pub(super) const FILE: &str = "engine-player-options.json";
const VERSION: u64 = 1;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Kept {
    /// Each option the player chose, by its name.
    pub options: BTreeMap<String, Value>,
    /// What the player gave each action, by its name.
    pub actions: KeptActions,
    /// The parts of the Engine the game has used by itself, so that their
    /// options are there on the title screen from the second start.
    pub used: BTreeSet<Part>,
}

/// The file's choices, and what of it could not be read, which costs only
/// itself.
pub(super) fn read(path: &Path) -> (Kept, Option<String>) {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return (Kept::default(), None)
        }
        Err(error) => {
            return (
                Kept::default(),
                Some(format!("{}: {error}", path.display())),
            )
        }
    };
    let mut stored: Value = match serde_json::from_str(&text) {
        Ok(stored) => stored,
        Err(error) => {
            return (
                Kept::default(),
                Some(format!("{}: {error}", path.display())),
            )
        }
    };
    if stored["version"].as_u64() != Some(VERSION) {
        let problem = format!("{}: not a version {VERSION} file", path.display());
        return (Kept::default(), Some(problem));
    }
    let options = match stored["options"].take() {
        Value::Object(options) => options.into_iter().collect(),
        _ => BTreeMap::new(),
    };
    let actions = match stored["actions"].take() {
        Value::Object(actions) => actions
            .into_iter()
            .filter_map(|(name, kept)| {
                let kept: KeptAction = serde_json::from_value(kept).ok()?;
                Some((name, kept))
            })
            .collect(),
        _ => KeptActions::new(),
    };
    let used = match stored["used"].take() {
        Value::Array(parts) => parts
            .into_iter()
            .filter_map(|part| serde_json::from_value(part).ok())
            .collect(),
        _ => BTreeSet::new(),
    };
    let kept = Kept {
        options,
        actions,
        used,
    };
    (kept, None)
}

/// Written beside and renamed over, so a crash never leaves half a file.
pub(super) fn write(path: &Path, kept: &Kept) -> Result<(), String> {
    let mut stored = json!({ "version": VERSION });
    if let (Value::Object(stored), Ok(Value::Object(kept))) =
        (&mut stored, serde_json::to_value(kept))
    {
        stored.extend(kept);
    }
    let text = serde_json::to_string_pretty(&stored).map_err(|error| error.to_string())?;
    if let Some(folder) = path.parent() {
        // A game nobody has saved in yet has no folder.
        fs::create_dir_all(folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    }
    let partial = path.with_extension("json.partial");
    fs::write(&partial, text).map_err(|error| format!("{}: {error}", partial.display()))?;
    fs::rename(&partial, path).map_err(|error| format!("{}: {error}", path.display()))
}
