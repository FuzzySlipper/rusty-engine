//! The declarations a host's input is configured from, as the host's
//! `--direct-intent` and `--physical-mapping` flags and a manifest's `input`
//! block spell them.

use runtime_input::{
    ControllerAxis, ControllerButton, DirectInputIntentDescriptor, InputAxis, InputContext,
    InputEdge, IntentValueKind, KeyboardControl, PointerButton, RuntimeInputMapping,
    RuntimeInputTrigger,
};

/// A direct intent as `--direct-intent` and the manifest's `input.intents`
/// declare one: `id=digital`, `id=axis` or `id=payload:contract`.
pub fn parse_direct_intent(value: &str) -> Result<DirectInputIntentDescriptor, String> {
    let (id, value_kind) = value
        .split_once('=')
        .ok_or("--direct-intent requires id=digital, id=axis, or id=payload:contract")?;
    if let Some(contract) = value_kind.strip_prefix("payload:") {
        return Ok(DirectInputIntentDescriptor::product_payload(id, contract));
    }
    let value_kind = match value_kind {
        "digital" => IntentValueKind::Digital,
        "axis" => IntentValueKind::Axis,
        _ => return Err("--direct-intent value kind must be digital or axis".to_owned()),
    };
    DirectInputIntentDescriptor::new(id, value_kind).map_err(|error| error.to_string())
}

/// A physical mapping as `--physical-mapping` and the manifest's
/// `input.mappings` declare one: `mapping-id=intent-id:<trigger>`.
pub fn parse_physical_mapping(value: &str) -> Result<RuntimeInputMapping, String> {
    let (mapping_id, declaration) = value
        .split_once('=')
        .ok_or("--physical-mapping requires mapping-id=intent-id:<trigger>")?;
    let mut tokens = declaration.split(':');
    let intent = tokens
        .next()
        .ok_or("--physical-mapping requires an intent id")?;
    let trigger_kind = tokens
        .next()
        .ok_or("--physical-mapping requires a trigger kind")?;
    let trigger = match trigger_kind {
        "key" => {
            let code =
                parse_keyboard_control(next_mapping_token(&mut tokens, "keyboard control")?)?;
            let edge = parse_input_edge(next_mapping_token(&mut tokens, "key edge")?)?;
            let (context, chord) = parse_mapping_qualifiers(&mut tokens, true)?;
            RuntimeInputTrigger::Key {
                code,
                edge,
                chord,
                context,
            }
        }
        "pointer-button" => RuntimeInputTrigger::PointerButton {
            button: parse_pointer_button(next_mapping_token(&mut tokens, "pointer button")?)?,
            edge: parse_input_edge(next_mapping_token(&mut tokens, "pointer-button edge")?)?,
            context: parse_mapping_qualifiers(&mut tokens, false)?.0,
        },
        "pointer-axis" => RuntimeInputTrigger::PointerAxis {
            axis: parse_input_axis(next_mapping_token(&mut tokens, "pointer axis")?)?,
            context: parse_mapping_qualifiers(&mut tokens, false)?.0,
        },
        "wheel" => RuntimeInputTrigger::Wheel {
            axis: parse_input_axis(next_mapping_token(&mut tokens, "wheel axis")?)?,
            context: parse_mapping_qualifiers(&mut tokens, false)?.0,
        },
        "controller-button" => RuntimeInputTrigger::ControllerButton {
            button: parse_controller_button(next_mapping_token(&mut tokens, "controller button")?)?,
            edge: parse_input_edge(next_mapping_token(&mut tokens, "controller-button edge")?)?,
            context: parse_mapping_qualifiers(&mut tokens, false)?.0,
        },
        "controller-button-value" => RuntimeInputTrigger::ControllerButtonValue {
            button: parse_controller_button(next_mapping_token(&mut tokens, "controller button")?)?,
            context: parse_mapping_qualifiers(&mut tokens, false)?.0,
        },
        "controller-axis" => RuntimeInputTrigger::ControllerAxis {
            axis: parse_controller_axis(next_mapping_token(&mut tokens, "controller axis")?)?,
            context: parse_mapping_qualifiers(&mut tokens, false)?.0,
        },
        _ => {
            return Err(format!(
                "--physical-mapping trigger `{trigger_kind}` is unsupported; expected key, pointer-button, pointer-axis, wheel, controller-button, controller-button-value, or controller-axis"
            ));
        }
    };
    Ok(RuntimeInputMapping::new(mapping_id, intent, trigger))
}

fn next_mapping_token<'a>(
    tokens: &mut impl Iterator<Item = &'a str>,
    expected: &str,
) -> Result<&'a str, String> {
    tokens
        .next()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("--physical-mapping requires a {expected}"))
}

fn parse_mapping_qualifiers<'a>(
    tokens: &mut impl Iterator<Item = &'a str>,
    allows_chord: bool,
) -> Result<(Option<InputContext>, Vec<KeyboardControl>), String> {
    let mut context = None;
    let mut chord = Vec::new();
    for qualifier in tokens {
        if let Some(value) = qualifier.strip_prefix("context=") {
            if context.is_some() {
                return Err("--physical-mapping may declare context only once".to_owned());
            }
            context = Some(InputContext::new(value));
        } else if let Some(value) = qualifier.strip_prefix("chord=") {
            if !allows_chord {
                return Err(
                    "--physical-mapping chord is supported only for key triggers".to_owned(),
                );
            }
            if !chord.is_empty() {
                return Err("--physical-mapping may declare chord only once".to_owned());
            }
            chord = parse_chord(value)?;
        } else {
            return Err(format!(
                "--physical-mapping qualifier `{qualifier}` is unsupported"
            ));
        }
    }
    Ok((context, chord))
}

fn parse_chord(value: &str) -> Result<Vec<KeyboardControl>, String> {
    value.split('+').map(parse_keyboard_control).collect()
}

fn parse_input_edge(value: &str) -> Result<InputEdge, String> {
    match value {
        "held" => Ok(InputEdge::Held),
        "pressed" => Ok(InputEdge::Pressed),
        "released" => Ok(InputEdge::Released),
        _ => Err(format!("--physical-mapping edge `{value}` is unsupported")),
    }
}

fn parse_keyboard_control(value: &str) -> Result<KeyboardControl, String> {
    let control = match value {
        "key-a" => KeyboardControl::KeyA,
        "key-b" => KeyboardControl::KeyB,
        "key-c" => KeyboardControl::KeyC,
        "key-d" => KeyboardControl::KeyD,
        "key-e" => KeyboardControl::KeyE,
        "key-f" => KeyboardControl::KeyF,
        "key-g" => KeyboardControl::KeyG,
        "key-h" => KeyboardControl::KeyH,
        "key-i" => KeyboardControl::KeyI,
        "key-j" => KeyboardControl::KeyJ,
        "key-k" => KeyboardControl::KeyK,
        "key-l" => KeyboardControl::KeyL,
        "key-m" => KeyboardControl::KeyM,
        "key-n" => KeyboardControl::KeyN,
        "key-o" => KeyboardControl::KeyO,
        "key-p" => KeyboardControl::KeyP,
        "key-q" => KeyboardControl::KeyQ,
        "key-r" => KeyboardControl::KeyR,
        "key-s" => KeyboardControl::KeyS,
        "key-t" => KeyboardControl::KeyT,
        "key-u" => KeyboardControl::KeyU,
        "key-v" => KeyboardControl::KeyV,
        "key-w" => KeyboardControl::KeyW,
        "key-x" => KeyboardControl::KeyX,
        "key-y" => KeyboardControl::KeyY,
        "key-z" => KeyboardControl::KeyZ,
        "digit-0" => KeyboardControl::Digit0,
        "digit-1" => KeyboardControl::Digit1,
        "digit-2" => KeyboardControl::Digit2,
        "digit-3" => KeyboardControl::Digit3,
        "digit-4" => KeyboardControl::Digit4,
        "digit-5" => KeyboardControl::Digit5,
        "digit-6" => KeyboardControl::Digit6,
        "digit-7" => KeyboardControl::Digit7,
        "digit-8" => KeyboardControl::Digit8,
        "digit-9" => KeyboardControl::Digit9,
        "space" => KeyboardControl::Space,
        "enter" => KeyboardControl::Enter,
        "escape" => KeyboardControl::Escape,
        "shift-left" => KeyboardControl::ShiftLeft,
        "shift-right" => KeyboardControl::ShiftRight,
        "control-left" => KeyboardControl::ControlLeft,
        "control-right" => KeyboardControl::ControlRight,
        "alt-left" => KeyboardControl::AltLeft,
        "alt-right" => KeyboardControl::AltRight,
        "arrow-up" => KeyboardControl::ArrowUp,
        "arrow-down" => KeyboardControl::ArrowDown,
        "arrow-left" => KeyboardControl::ArrowLeft,
        "arrow-right" => KeyboardControl::ArrowRight,
        "backspace" => KeyboardControl::Backspace,
        "f1" => KeyboardControl::F1,
        "f2" => KeyboardControl::F2,
        "f3" => KeyboardControl::F3,
        "f4" => KeyboardControl::F4,
        "f5" => KeyboardControl::F5,
        "f6" => KeyboardControl::F6,
        "f7" => KeyboardControl::F7,
        "f8" => KeyboardControl::F8,
        "f9" => KeyboardControl::F9,
        "f10" => KeyboardControl::F10,
        "f11" => KeyboardControl::F11,
        "f12" => KeyboardControl::F12,
        _ => {
            return Err(format!(
                "--physical-mapping keyboard control `{value}` is unsupported"
            ));
        }
    };
    Ok(control)
}

fn parse_pointer_button(value: &str) -> Result<PointerButton, String> {
    match value {
        "primary" => Ok(PointerButton::Primary),
        "secondary" => Ok(PointerButton::Secondary),
        "middle" => Ok(PointerButton::Middle),
        _ => Err(format!(
            "--physical-mapping pointer button `{value}` is unsupported"
        )),
    }
}

fn parse_input_axis(value: &str) -> Result<InputAxis, String> {
    match value {
        "x" => Ok(InputAxis::X),
        "y" => Ok(InputAxis::Y),
        _ => Err(format!("--physical-mapping axis `{value}` is unsupported")),
    }
}

fn parse_controller_button(value: &str) -> Result<ControllerButton, String> {
    match value {
        "button-0" => Ok(ControllerButton::Button0),
        "button-1" => Ok(ControllerButton::Button1),
        "button-2" => Ok(ControllerButton::Button2),
        "button-3" => Ok(ControllerButton::Button3),
        "button-4" => Ok(ControllerButton::Button4),
        "button-5" => Ok(ControllerButton::Button5),
        "button-6" => Ok(ControllerButton::Button6),
        "button-7" => Ok(ControllerButton::Button7),
        "button-8" => Ok(ControllerButton::Button8),
        "button-9" => Ok(ControllerButton::Button9),
        "button-10" => Ok(ControllerButton::Button10),
        "button-11" => Ok(ControllerButton::Button11),
        "button-12" => Ok(ControllerButton::Button12),
        "button-13" => Ok(ControllerButton::Button13),
        "button-14" => Ok(ControllerButton::Button14),
        "button-15" => Ok(ControllerButton::Button15),
        _ => Err(format!(
            "--physical-mapping controller button `{value}` is unsupported"
        )),
    }
}

fn parse_controller_axis(value: &str) -> Result<ControllerAxis, String> {
    match value {
        "axis-0" => Ok(ControllerAxis::Axis0),
        "axis-1" => Ok(ControllerAxis::Axis1),
        "axis-2" => Ok(ControllerAxis::Axis2),
        "axis-3" => Ok(ControllerAxis::Axis3),
        _ => Err(format!(
            "--physical-mapping controller axis `{value}` is unsupported"
        )),
    }
}
