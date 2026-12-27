//! The Engine's own options, each with the part of the Engine it belongs to:
//! the menu shows it where the game uses that part.

use super::declared::{Choice, Declared, Kind};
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
    MouseLook,
    StickLook,
    StickDeadZone,
    FieldOfView,
    CameraMotion,
    InterfaceSize,
    TextSize,
    StrongerContrast,
}

impl From<NativePlayerOptionPart> for Part {
    fn from(part: NativePlayerOptionPart) -> Self {
        match part {
            NativePlayerOptionPart::Effects => Self::Effects,
            NativePlayerOptionPart::Ambience => Self::Ambience,
            NativePlayerOptionPart::InterfaceSounds => Self::InterfaceSounds,
            NativePlayerOptionPart::Music => Self::Music,
            NativePlayerOptionPart::MouseLook => Self::MouseLook,
            NativePlayerOptionPart::StickLook => Self::StickLook,
            NativePlayerOptionPart::StickDeadZone => Self::StickDeadZone,
            NativePlayerOptionPart::FieldOfView => Self::FieldOfView,
            NativePlayerOptionPart::CameraMotion => Self::CameraMotion,
            NativePlayerOptionPart::InterfaceSize => Self::InterfaceSize,
            NativePlayerOptionPart::TextSize => Self::TextSize,
            NativePlayerOptionPart::StrongerContrast => Self::StrongerContrast,
        }
    }
}

pub(super) const OVERALL_VOLUME: &str = "soundVolume";
pub(super) const MUSIC_VOLUME: &str = "musicVolume";
pub(super) const EFFECTS_VOLUME: &str = "effectsVolume";
pub(super) const AMBIENCE_VOLUME: &str = "ambienceVolume";
pub(super) const INTERFACE_VOLUME: &str = "interfaceVolume";
pub(super) const MOUSE_SPEED: &str = "mouseSpeed";
pub(super) const MOUSE_INVERTED: &str = "mouseInverted";
pub(super) const STICK_SPEED: &str = "stickSpeed";
pub(super) const STICK_INVERTED: &str = "stickInverted";
pub(super) const STICK_DEAD_ZONE: &str = "stickDeadZone";
pub(super) const STICKS_SWAPPED: &str = "sticksSwapped";
pub(super) const FIELD_OF_VIEW: &str = "fieldOfView";
pub(super) const CAMERA_MOTION: &str = "cameraMotion";
pub(super) const INTERFACE_SIZE: &str = "interfaceSize";
pub(super) const TEXT_SIZE: &str = "textSize";
pub(super) const STRONGER_CONTRAST: &str = "strongerContrast";
pub(super) const BACKGROUND_FRAME_RATE: &str = "backgroundFrameRate";
pub(super) const BACKGROUND_SOUND: &str = "backgroundSound";

/// The options that are there only where the game has a window of its own.
pub(super) const OF_A_WINDOW: [&str; 2] = [BACKGROUND_FRAME_RATE, BACKGROUND_SOUND];

const SOUNDS: &[Part] = &[
    Part::Effects,
    Part::Ambience,
    Part::InterfaceSounds,
    Part::Music,
];

/// Every option of the Engine's own, in the menu's order, with the parts any
/// of which shows it; one without parts belongs to every game.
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
        (
            SOUNDS,
            Declared {
                description: "The game is heard while another window is in front.".to_owned(),
                tab: "sound".to_owned(),
                kind: Kind::Toggle,
                start: 1.0,
                ..range(BACKGROUND_SOUND, "Sound in the background", [0.0; 3], "")
            },
        ),
        (
            &[],
            Declared {
                description: "The most frames drawn each second while another window is in \
                              front. Fewer leave more of the graphics card to other \
                              programs. The game itself goes on at full speed."
                    .to_owned(),
                tab: "video".to_owned(),
                group: "Display".to_owned(),
                kind: Kind::Choice(vec![
                    choice("30", "30 a second"),
                    choice("60", "60 a second"),
                    choice(FULL_FRAME_RATE, "Full"),
                ]),
                start: 1.0,
                ..range(
                    BACKGROUND_FRAME_RATE,
                    "Frame rate in the background",
                    [0.0; 3],
                    "",
                )
            },
        ),
        (
            &[Part::FieldOfView],
            Declared {
                description: "How much of the world is in view. A wider view makes far \
                              things smaller."
                    .to_owned(),
                tab: "video".to_owned(),
                group: "View".to_owned(),
                start: 70.0,
                ..range(FIELD_OF_VIEW, "Field of view", [50.0, 120.0, 1.0], "°")
            },
        ),
        (
            &[Part::CameraMotion],
            Declared {
                description: "How much the view bobs and shakes. Turn it down if it makes \
                              you unwell."
                    .to_owned(),
                tab: "video".to_owned(),
                group: "View".to_owned(),
                ..range(CAMERA_MOTION, "Camera motion", [0.0, 100.0, 5.0], "%")
            },
        ),
        (
            &[Part::InterfaceSize],
            Declared {
                tab: "video".to_owned(),
                group: "Interface".to_owned(),
                ..range(INTERFACE_SIZE, "Interface size", [70.0, 160.0, 5.0], "%")
            },
        ),
        (
            &[Part::TextSize],
            Declared {
                description: "Larger words, on top of the interface size.".to_owned(),
                tab: "video".to_owned(),
                group: "Interface".to_owned(),
                ..range(TEXT_SIZE, "Text size", [100.0, 200.0, 10.0], "%")
            },
        ),
        (
            &[Part::StrongerContrast],
            Declared {
                description: "Brighter words and lines on darker grounds.".to_owned(),
                tab: "video".to_owned(),
                group: "Interface".to_owned(),
                kind: Kind::Toggle,
                start: 0.0,
                ..range(STRONGER_CONTRAST, "Stronger contrast", [0.0; 3], "")
            },
        ),
        (
            &[Part::MouseLook],
            looking(MOUSE_SPEED, "Mouse speed", "Mouse"),
        ),
        (
            &[Part::MouseLook],
            inverted(MOUSE_INVERTED, "Invert mouse up and down", "Mouse"),
        ),
        (
            &[Part::StickLook],
            looking(STICK_SPEED, "Stick speed", "Controller"),
        ),
        (
            &[Part::StickLook],
            inverted(STICK_INVERTED, "Invert stick up and down", "Controller"),
        ),
        (
            &[Part::StickLook],
            Declared {
                description: "The left stick looks and the right one moves.".to_owned(),
                ..inverted(STICKS_SWAPPED, "Swap sticks", "Controller")
            },
        ),
        (
            &[Part::StickDeadZone],
            Declared {
                description: "How far a stick moves before it counts. Raise it if the view \
                              drifts by itself."
                    .to_owned(),
                tab: "controls".to_owned(),
                group: "Controller".to_owned(),
                start: 15.0,
                ..range(STICK_DEAD_ZONE, "Dead zone", [0.0, 50.0, 1.0], "%")
            },
        ),
    ]
});

/// The choice of [`BACKGROUND_FRAME_RATE`] that is no limit; the others are
/// frames a second.
const FULL_FRAME_RATE: &str = "full";

fn choice(name: &str, label: &str) -> Choice {
    Choice {
        name: name.to_owned(),
        label: label.to_owned(),
    }
}

/// A range that starts at 100.
fn range(name: &str, label: &str, [minimum, maximum, step]: [f64; 3], unit: &str) -> Declared {
    Declared {
        name: name.to_owned(),
        label: label.to_owned(),
        description: String::new(),
        tab: String::new(),
        group: String::new(),
        kind: Kind::Range {
            minimum,
            maximum,
            step,
            unit: unit.to_owned(),
        },
        start: 100.0,
    }
}

fn volume(name: &str, label: &str, description: &str) -> Declared {
    Declared {
        description: description.to_owned(),
        tab: "sound".to_owned(),
        ..range(name, label, [0.0, 100.0, 5.0], "%")
    }
}

fn looking(name: &str, label: &str, group: &str) -> Declared {
    Declared {
        tab: "controls".to_owned(),
        group: group.to_owned(),
        ..range(name, label, [10.0, 400.0, 5.0], "%")
    }
}

fn inverted(name: &str, label: &str, group: &str) -> Declared {
    Declared {
        kind: Kind::Toggle,
        start: 0.0,
        ..looking(name, label, group)
    }
}

pub(super) fn engine_option(name: &str) -> Option<&'static Declared> {
    ENGINE_OPTIONS
        .iter()
        .map(|(_, option)| option)
        .find(|option| option.name == name)
}
