//! What an option is: its words, what it can be set to, and how a value is
//! written for the menu, the store and a typed line.

use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Choice {
    pub name: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Kind {
    Range {
        minimum: f64,
        maximum: f64,
        step: f64,
        unit: String,
    },
    Toggle,
    /// Its value is the place of a choice.
    Choice(Vec<Choice>),
}

/// One option as the menu shows it. A value is a number: 0 or 1 for a
/// toggle, a place in the list for a choice.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Declared {
    pub name: String,
    pub label: String,
    pub description: String,
    pub tab: String,
    pub group: String,
    pub kind: Kind,
    pub start: f64,
}

/// A range's values are written with this many places at most, so that steps
/// of a tenth read as tenths.
const PLACES: f64 = 1e6;

/// A number as it was written: a game's 0.05 comes as the nearest `float`.
pub(super) fn written(value: f64) -> f64 {
    (value * PLACES).round() / PLACES
}

impl Declared {
    /// The nearest value the option can have; none where there is none.
    pub fn fit(&self, value: f64) -> Option<f64> {
        match &self.kind {
            Kind::Range {
                minimum,
                maximum,
                step,
                ..
            } => value.is_finite().then(|| {
                let stepped = if *step > 0.0 {
                    minimum + ((value - minimum) / step).round() * step
                } else {
                    value
                };
                let held = stepped.max(*minimum).min(*maximum);
                written(held)
            }),
            Kind::Toggle => (value == 0.0 || value == 1.0).then_some(value),
            Kind::Choice(choices) => {
                (value >= 0.0 && value.fract() == 0.0 && value < choices.len() as f64)
                    .then_some(value)
            }
        }
    }

    /// A value from the menu or the store.
    pub fn read_json(&self, value: &Value) -> Option<f64> {
        match &self.kind {
            Kind::Range { .. } => self.fit(value.as_f64()?),
            Kind::Toggle => value.as_bool().map(f64::from),
            Kind::Choice(_) => self.choice(value.as_str()?),
        }
    }

    pub fn to_json(&self, value: f64) -> Value {
        match &self.kind {
            Kind::Range { .. } => json!(value),
            Kind::Toggle => json!(value != 0.0),
            Kind::Choice(_) => json!(self.to_text(value)),
        }
    }

    /// A value as somebody types it.
    pub fn read_text(&self, text: &str) -> Option<f64> {
        match &self.kind {
            Kind::Range { .. } => self.fit(text.parse().ok()?),
            Kind::Toggle => match text {
                "on" | "true" => Some(1.0),
                "off" | "false" => Some(0.0),
                _ => None,
            },
            Kind::Choice(choices) => choices
                .iter()
                .position(|choice| choice.name.eq_ignore_ascii_case(text))
                .map(|place| place as f64),
        }
    }

    pub fn to_text(&self, value: f64) -> String {
        match &self.kind {
            Kind::Range { .. } => value.to_string(),
            Kind::Toggle => if value == 0.0 { "off" } else { "on" }.to_owned(),
            Kind::Choice(choices) => choices
                .get(value as usize)
                .map(|choice| choice.name.clone())
                .unwrap_or_default(),
        }
    }

    fn choice(&self, name: &str) -> Option<f64> {
        let Kind::Choice(choices) = &self.kind else {
            return None;
        };
        let place = choices.iter().position(|choice| choice.name == name)?;
        Some(place as f64)
    }

    /// What it can be set to, in words, for a refusal.
    pub fn takes(&self) -> String {
        match &self.kind {
            Kind::Range {
                minimum,
                maximum,
                unit,
                ..
            } => format!("a number from {minimum} to {maximum} {unit}")
                .trim_end()
                .to_owned(),
            Kind::Toggle => "on or off".to_owned(),
            Kind::Choice(choices) => {
                let names: Vec<_> = choices.iter().map(|choice| choice.name.as_str()).collect();
                format!("one of {}", names.join(", "))
            }
        }
    }

    /// The menu's entry, with the same fields as a renderer setting's
    /// (`render_model::RendererSettingOption`).
    pub fn entry(&self, value: f64, chosen: bool) -> Value {
        let mut entry = json!({
            "id": self.name,
            "label": self.label,
            "description": self.description,
            "tab": self.tab,
            "group": self.group,
            "value": self.to_json(value),
            "gameDefault": self.to_json(self.start),
            "chosen": chosen,
        });
        let kind = match &self.kind {
            Kind::Range {
                minimum,
                maximum,
                step,
                unit,
            } => json!({
                "kind": "range", "min": minimum, "max": maximum, "step": step, "unit": unit,
            }),
            Kind::Toggle => json!({ "kind": "toggle" }),
            Kind::Choice(choices) => {
                let choices: Vec<_> = choices
                    .iter()
                    .map(|choice| json!({ "value": choice.name, "label": choice.label }))
                    .collect();
                json!({ "kind": "choice", "choices": choices })
            }
        };
        if let (Value::Object(entry), Value::Object(kind)) = (&mut entry, kind) {
            entry.extend(kind);
        }
        entry
    }
}
