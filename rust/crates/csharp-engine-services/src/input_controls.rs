//! The physical controls on both sides of the ABI. Each keeps one name in
//! `runtime-input` and in the ABI, so one list per kind maps both ways; a
//! control added to either without the other does not compile.

use csharp_engine_abi::{
    NativeControllerAxis, NativeControllerButton, NativeKeyboardControl, NativePointerButton,
};
use runtime_input::{ControllerAxis, ControllerButton, KeyboardControl, PointerButton};

/// A control the ABI names, or `None` where it names none.
pub trait NativeControl: Sized {
    type Native;
    fn from_native(native: Self::Native) -> Option<Self>;
    fn native(self) -> Self::Native;
}

macro_rules! controls {
    ($control:ident, $native:ident, [$($name:ident,)*]) => {
        impl NativeControl for $control {
            type Native = $native;
            fn from_native(native: $native) -> Option<Self> {
                match native {
                    $native::None => None,
                    $($native::$name => Some(Self::$name),)*
                }
            }
            fn native(self) -> $native {
                match self {
                    $(Self::$name => $native::$name,)*
                }
            }
        }
    };
}

controls!(
    KeyboardControl,
    NativeKeyboardControl,
    [
        KeyA,
        KeyB,
        KeyC,
        KeyD,
        KeyE,
        KeyF,
        KeyG,
        KeyH,
        KeyI,
        KeyJ,
        KeyK,
        KeyL,
        KeyM,
        KeyN,
        KeyO,
        KeyP,
        KeyQ,
        KeyR,
        KeyS,
        KeyT,
        KeyU,
        KeyV,
        KeyW,
        KeyX,
        KeyY,
        KeyZ,
        Digit0,
        Digit1,
        Digit2,
        Digit3,
        Digit4,
        Digit5,
        Digit6,
        Digit7,
        Digit8,
        Digit9,
        Space,
        Enter,
        Escape,
        ShiftLeft,
        ShiftRight,
        ControlLeft,
        ControlRight,
        AltLeft,
        AltRight,
        ArrowUp,
        ArrowDown,
        ArrowLeft,
        ArrowRight,
        Backspace,
        F1,
        F2,
        F3,
        F4,
        F5,
        F6,
        F7,
        F8,
        F9,
        F10,
        F11,
        F12,
        Tab,
        CapsLock,
        Backquote,
        Minus,
        Equal,
        BracketLeft,
        BracketRight,
        Backslash,
        IntlBackslash,
        Semicolon,
        Quote,
        Comma,
        Period,
        Slash,
        Insert,
        Delete,
        Home,
        End,
        PageUp,
        PageDown,
        Numpad0,
        Numpad1,
        Numpad2,
        Numpad3,
        Numpad4,
        Numpad5,
        Numpad6,
        Numpad7,
        Numpad8,
        Numpad9,
        NumpadAdd,
        NumpadSubtract,
        NumpadMultiply,
        NumpadDivide,
        NumpadDecimal,
        NumpadEnter,
    ]
);

controls!(
    PointerButton,
    NativePointerButton,
    [Primary, Secondary, Middle, Back, Forward,]
);

controls!(
    ControllerButton,
    NativeControllerButton,
    [
        Button0, Button1, Button2, Button3, Button4, Button5, Button6, Button7, Button8, Button9,
        Button10, Button11, Button12, Button13, Button14, Button15,
    ]
);

controls!(
    ControllerAxis,
    NativeControllerAxis,
    [Axis0, Axis1, Axis2, Axis3,]
);
