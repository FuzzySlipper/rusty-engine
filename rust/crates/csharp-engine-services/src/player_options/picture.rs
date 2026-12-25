//! The picture's options, which the host's renderer answers for: its settings
//! catalogue (`render_model::RENDERER_SETTING_OPTIONS`) beside the game's
//! options in one menu, and in one list for a line that somebody types.

use super::declared::{Choice, Declared, Kind};
use serde_json::{json, Value};
use std::sync::Arc;

/// Answers with the renderer's catalogue, after a change where one is given,
/// or why that is refused.
pub type Picture = Arc<dyn Fn(Option<&Value>) -> Result<Value, String> + Send + Sync>;

/// The tab the picture's options are on.
pub(super) const TAB: &str = "video";
/// The group that comes before the Engine's other options on that tab.
const FIRST_GROUP: &str = "Display";

/// The renderer's entries, and the presets over them.
#[derive(Default)]
pub(super) struct Entries {
    pub display: Vec<Value>,
    pub others: Vec<Value>,
    pub presets: Value,
}

impl Entries {
    pub fn of(picture: Option<&Picture>) -> Self {
        let Some(mut catalogue) = picture.and_then(|picture| picture(None).ok()) else {
            return Self::default();
        };
        let Value::Array(mut entries) = catalogue["options"].take() else {
            return Self::default();
        };
        for entry in &mut entries {
            entry["tab"] = json!(TAB);
        }
        let (display, others) = entries
            .into_iter()
            .partition(|entry| entry["group"] == FIRST_GROUP);
        Self {
            display,
            others,
            presets: catalogue["presets"].take(),
        }
    }

    pub fn has(&self, name: &str) -> bool {
        let mut entries = self.display.iter().chain(&self.others);
        entries.any(|entry| entry["id"] == name)
    }
}

/// An option with its value as it is asked for, and what is to be said about
/// it, such as why the device does not draw it.
pub(super) struct Listed {
    pub option: Declared,
    pub value: f64,
    pub chosen: bool,
    pub note: String,
}

impl Listed {
    /// An entry of the renderer's, as an option of the game's is held.
    pub fn of(entry: &Value) -> Option<Self> {
        let word = |field: &str| entry[field].as_str().unwrap_or_default().to_owned();
        let number = |field: &str| entry[field].as_f64();
        let kind = match entry["kind"].as_str()? {
            "range" => Kind::Range {
                minimum: number("min")?,
                maximum: number("max")?,
                step: number("step")?,
                unit: word("unit"),
            },
            "toggle" => Kind::Toggle,
            _ => {
                let choices = entry["choices"].as_array()?.iter().map(|choice| Choice {
                    name: choice["value"].as_str().unwrap_or_default().to_owned(),
                    label: choice["label"].as_str().unwrap_or_default().to_owned(),
                });
                Kind::Choice(choices.collect())
            }
        };
        let mut option = Declared {
            name: word("id"),
            label: word("label"),
            description: word("description"),
            tab: word("tab"),
            group: word("group"),
            kind,
            start: 0.0,
        };
        option.start = option.read_json(&entry["gameDefault"]).unwrap_or_default();
        let value = option.read_json(&entry["requested"])?;
        let note = [&entry["refused"], &entry["pending"]]
            .into_iter()
            .find_map(Value::as_str);
        Some(Self {
            option,
            value,
            chosen: entry["chosen"] == true,
            note: note.unwrap_or_default().to_owned(),
        })
    }
}
