//! The Engine's own options, each with the part of the Engine it belongs to:
//! the menu shows it where the game uses that part.

use super::declared::{Declared, Kind};
use csharp_engine_abi::NativePlayerOptionPart;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

/// A part of the Engine with options of its own, as the store writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Part {
    Effects,
    Ambience,
    InterfaceSounds,
    Music,
}

impl From<NativePlayerOptionPart> for Part {
    fn from(part: NativePlayerOptionPart) -> Self {
        match part {
            NativePlayerOptionPart::Effects => Self::Effects,
            NativePlayerOptionPart::Ambience => Self::Ambience,
            NativePlayerOptionPart::InterfaceSounds => Self::InterfaceSounds,
            NativePlayerOptionPart::Music => Self::Music,
        }
    }
}

pub(super) const OVERALL_VOLUME: &str = "soundVolume";
pub(super) const MUSIC_VOLUME: &str = "musicVolume";
pub(super) const EFFECTS_VOLUME: &str = "effectsVolume";
pub(super) const AMBIENCE_VOLUME: &str = "ambienceVolume";
pub(super) const INTERFACE_VOLUME: &str = "interfaceVolume";

const SOUNDS: &[Part] = &[
    Part::Effects,
    Part::Ambience,
    Part::InterfaceSounds,
    Part::Music,
];

/// Every option of the Engine's own, in the menu's order, with the parts any
/// of which shows it.
pub(super) static ENGINE_OPTIONS: LazyLock<Vec<(&[Part], Declared)>> = LazyLock::new(|| {
    vec![
        (
            SOUNDS,
            volume(OVERALL_VOLUME, "Overall", "Everything the game plays."),
        ),
        (&[Part::Music], volume(MUSIC_VOLUME, "Music", "")),
        (
            &[Part::Effects],
            volume(EFFECTS_VOLUME, "Effects", "What happens in the world."),
        ),
        (
            &[Part::Ambience],
            volume(
                AMBIENCE_VOLUME,
                "Ambience",
                "Wind, water and other sounds of a place.",
            ),
        ),
        (
            &[Part::InterfaceSounds],
            volume(INTERFACE_VOLUME, "Interface", "Menus and messages."),
        ),
    ]
});

fn volume(name: &str, label: &str, description: &str) -> Declared {
    Declared {
        name: name.to_owned(),
        label: label.to_owned(),
        description: description.to_owned(),
        tab: "sound".to_owned(),
        group: String::new(),
        kind: Kind::Range {
            minimum: 0.0,
            maximum: 100.0,
            step: 5.0,
            unit: "%".to_owned(),
        },
        start: 100.0,
    }
}

pub(super) fn engine_option(name: &str) -> Option<&'static Declared> {
    ENGINE_OPTIONS
        .iter()
        .map(|(_, option)| option)
        .find(|option| option.name == name)
}
