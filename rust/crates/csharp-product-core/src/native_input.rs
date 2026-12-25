use super::*;
use csharp_engine_services::NativeControl;

// The Engine-owned Product Browser Host uses this same default when its
// generated bundle does not supply an input-context override. Keeping the
// standard native runtime on that typed host default lets generated physical
// input reach RuntimeInputLane without product-local bundle edits.
const STANDARD_INPUT_CONTEXT: &str = "gameplay.default";

pub(crate) fn native_input_value_kind(value_kind: IntentValueKind) -> NativeInputValueKind {
    match value_kind {
        IntentValueKind::Digital => NativeInputValueKind::Digital,
        IntentValueKind::Axis => NativeInputValueKind::Axis,
        IntentValueKind::ProductPayload => NativeInputValueKind::ProductPayload,
    }
}

pub(crate) fn standard_input_context() -> InputContext {
    InputContext::new(STANDARD_INPUT_CONTEXT)
}

pub(crate) fn clear_input_owned(
    binding: RuntimeInputBinding,
    reason: InputClearReason,
) -> NativeInputOwned {
    let mut native = input_owned(
        0,
        binding,
        standard_input_context().as_str().as_bytes().to_vec(),
    );
    native.kind = NativeInputEventKind::Clear;
    native.device = NativeInputDevice::Runtime;
    native.channel = NativeInputChannel::Clear;
    native.clear_reason = clear_reason(reason);
    native.label = format!("{reason:?}").into_bytes();
    native
}

pub(crate) struct NativeInputOwned {
    pub(crate) kind: NativeInputEventKind,
    pub(crate) edge: NativeInputEdge,
    device: NativeInputDevice,
    channel: NativeInputChannel,
    axis: NativeInputAxis,
    pub(crate) keyboard: NativeKeyboardControl,
    pointer_button: NativePointerButton,
    controller_button: NativeControllerButton,
    controller_axis: NativeControllerAxis,
    pub(crate) clear_reason: NativeInputClearReason,
    value_kind: NativeInputValueKind,
    phase: NativeInputPhase,
    provenance: NativeInputProvenance,
    binding: NativeInputBinding,
    sequence: u64,
    x: f32,
    y: f32,
    has_position: bool,
    label: Vec<u8>,
    mapping_id: Vec<u8>,
    intent: Vec<u8>,
    context: Vec<u8>,
    payload_contract: Vec<u8>,
    payload_data: Vec<u8>,
}

impl NativeInputOwned {
    pub(crate) fn as_native(&self) -> NativeInputEvent {
        NativeInputEvent {
            kind: self.kind,
            edge: self.edge,
            device: self.device,
            channel: self.channel,
            axis: self.axis,
            keyboard: self.keyboard,
            pointer_button: self.pointer_button,
            controller_button: self.controller_button,
            controller_axis: self.controller_axis,
            clear_reason: self.clear_reason,
            value_kind: self.value_kind,
            phase: self.phase,
            provenance: self.provenance,
            binding: self.binding,
            sequence: NativeInputSequence {
                value: self.sequence,
            },
            x: self.x,
            y: self.y,
            has_position: self.has_position,
            label: self.label.as_ptr(),
            label_len: self.label.len(),
            mapping_id: self.mapping_id.as_ptr(),
            mapping_id_len: self.mapping_id.len(),
            intent: self.intent.as_ptr(),
            intent_len: self.intent.len(),
            context: self.context.as_ptr(),
            context_len: self.context.len(),
            payload_contract: self.payload_contract.as_ptr(),
            payload_contract_len: self.payload_contract.len(),
            payload_data: self.payload_data.as_ptr(),
            payload_data_len: self.payload_data.len(),
        }
    }
}

pub(crate) fn native_input_mapping(
    mapping: &RuntimeInputMapping,
    chord_storage: &mut Vec<Vec<NativeKeyboardControl>>,
) -> NativeInputMapping {
    let (context, context_len) = mapping
        .trigger()
        .context()
        .map_or((ptr::null(), 0), |value| {
            (value.as_str().as_bytes().as_ptr(), value.as_str().len())
        });
    let mut native = NativeInputMapping {
        id: mapping.id().as_bytes().as_ptr(),
        id_len: mapping.id().len(),
        intent: mapping.intent().as_bytes().as_ptr(),
        intent_len: mapping.intent().len(),
        trigger_kind: NativeInputTriggerKind::Key,
        edge: NativeInputEdge::None,
        axis: NativeInputAxis::None,
        keyboard: NativeKeyboardControl::None,
        pointer_button: NativePointerButton::None,
        controller_button: NativeControllerButton::None,
        controller_axis: NativeControllerAxis::None,
        chord: ptr::null(),
        chord_len: 0,
        context,
        context_len,
    };
    match mapping.trigger() {
        RuntimeInputTrigger::Key {
            code, edge, chord, ..
        } => {
            native.trigger_kind = NativeInputTriggerKind::Key;
            native.edge = configured_edge(*edge);
            native.keyboard = code.native();
            let converted = chord.iter().copied().map(NativeControl::native).collect();
            chord_storage.push(converted);
            let stored = chord_storage
                .last()
                .expect("the just-pushed keyboard chord remains present");
            native.chord = stored.as_ptr();
            native.chord_len = stored.len();
        }
        RuntimeInputTrigger::PointerButton { button, edge, .. } => {
            native.trigger_kind = NativeInputTriggerKind::PointerButton;
            native.edge = configured_edge(*edge);
            native.pointer_button = button.native();
        }
        RuntimeInputTrigger::PointerAxis { axis, .. } => {
            native.trigger_kind = NativeInputTriggerKind::PointerAxis;
            native.axis = input_axis(*axis);
        }
        RuntimeInputTrigger::Wheel { axis, .. } => {
            native.trigger_kind = NativeInputTriggerKind::Wheel;
            native.axis = input_axis(*axis);
        }
        RuntimeInputTrigger::ControllerButton { button, edge, .. } => {
            native.trigger_kind = NativeInputTriggerKind::ControllerButton;
            native.edge = configured_edge(*edge);
            native.controller_button = button.native();
        }
        RuntimeInputTrigger::ControllerButtonValue { button, .. } => {
            native.trigger_kind = NativeInputTriggerKind::ControllerButtonValue;
            native.controller_button = button.native();
        }
        RuntimeInputTrigger::ControllerAxis { axis, .. } => {
            native.trigger_kind = NativeInputTriggerKind::ControllerAxis;
            native.controller_axis = axis.native();
        }
    }
    native
}

pub(crate) fn native_event(event: &RuntimeInputEvent) -> NativeInputOwned {
    match event {
        RuntimeInputEvent::Physical(physical) => {
            let mut native = input_owned(
                physical.sequence(),
                physical.runtime(),
                physical.context().as_str().as_bytes().to_vec(),
            );
            let (
                kind,
                edge,
                device,
                channel,
                axis,
                keyboard,
                pointer_button,
                controller_button,
                controller_axis,
                clear_reason,
                x,
                y,
                label,
            ) = match physical.fact() {
                runtime_input::RuntimeInputFact::Key { code, edge } => (
                    NativeInputEventKind::Key,
                    edge_value(*edge),
                    NativeInputDevice::Keyboard,
                    NativeInputChannel::Key,
                    NativeInputAxis::None,
                    code.native(),
                    NativePointerButton::None,
                    NativeControllerButton::None,
                    NativeControllerAxis::None,
                    NativeInputClearReason::None,
                    0.0,
                    0.0,
                    format!("{code:?}"),
                ),
                runtime_input::RuntimeInputFact::PointerButton {
                    button,
                    edge,
                    position,
                } => (
                    NativeInputEventKind::PointerButton,
                    edge_value(*edge),
                    NativeInputDevice::Pointer,
                    NativeInputChannel::Button,
                    NativeInputAxis::None,
                    NativeKeyboardControl::None,
                    button.native(),
                    NativeControllerButton::None,
                    NativeControllerAxis::None,
                    NativeInputClearReason::None,
                    position.map_or(0.0, |at| at.x.value()),
                    position.map_or(0.0, |at| at.y.value()),
                    format!("{button:?}"),
                ),
                runtime_input::RuntimeInputFact::PointerPosition(at) => (
                    NativeInputEventKind::PointerPosition,
                    NativeInputEdge::None,
                    NativeInputDevice::Pointer,
                    NativeInputChannel::PointerPosition,
                    NativeInputAxis::None,
                    NativeKeyboardControl::None,
                    NativePointerButton::None,
                    NativeControllerButton::None,
                    NativeControllerAxis::None,
                    NativeInputClearReason::None,
                    at.x.value(),
                    at.y.value(),
                    String::new(),
                ),
                runtime_input::RuntimeInputFact::PointerDelta { x, y } => (
                    NativeInputEventKind::PointerDelta,
                    NativeInputEdge::None,
                    NativeInputDevice::Pointer,
                    NativeInputChannel::PointerDelta,
                    NativeInputAxis::None,
                    NativeKeyboardControl::None,
                    NativePointerButton::None,
                    NativeControllerButton::None,
                    NativeControllerAxis::None,
                    NativeInputClearReason::None,
                    x.value(),
                    y.value(),
                    String::new(),
                ),
                runtime_input::RuntimeInputFact::Wheel { x, y } => (
                    NativeInputEventKind::Wheel,
                    NativeInputEdge::None,
                    NativeInputDevice::Pointer,
                    NativeInputChannel::Wheel,
                    NativeInputAxis::None,
                    NativeKeyboardControl::None,
                    NativePointerButton::None,
                    NativeControllerButton::None,
                    NativeControllerAxis::None,
                    NativeInputClearReason::None,
                    x.value(),
                    y.value(),
                    String::new(),
                ),
                runtime_input::RuntimeInputFact::ControllerButton { button, edge } => (
                    NativeInputEventKind::ControllerButton,
                    edge_value(*edge),
                    NativeInputDevice::Controller,
                    NativeInputChannel::Button,
                    NativeInputAxis::None,
                    NativeKeyboardControl::None,
                    NativePointerButton::None,
                    button.native(),
                    NativeControllerAxis::None,
                    NativeInputClearReason::None,
                    0.0,
                    0.0,
                    format!("{button:?}"),
                ),
                runtime_input::RuntimeInputFact::ControllerAxis { axis, value } => (
                    NativeInputEventKind::ControllerAxis,
                    NativeInputEdge::None,
                    NativeInputDevice::Controller,
                    NativeInputChannel::Axis,
                    NativeInputAxis::None,
                    NativeKeyboardControl::None,
                    NativePointerButton::None,
                    NativeControllerButton::None,
                    axis.native(),
                    NativeInputClearReason::None,
                    value.value(),
                    0.0,
                    format!("{axis:?}"),
                ),
                runtime_input::RuntimeInputFact::ControllerButtonValue { button, value } => (
                    NativeInputEventKind::ControllerButtonValue,
                    NativeInputEdge::None,
                    NativeInputDevice::Controller,
                    NativeInputChannel::Button,
                    NativeInputAxis::None,
                    NativeKeyboardControl::None,
                    NativePointerButton::None,
                    button.native(),
                    NativeControllerAxis::None,
                    NativeInputClearReason::None,
                    value.value(),
                    0.0,
                    format!("{button:?}"),
                ),
                runtime_input::RuntimeInputFact::Clear { reason } => (
                    NativeInputEventKind::Clear,
                    NativeInputEdge::None,
                    NativeInputDevice::Runtime,
                    NativeInputChannel::Clear,
                    NativeInputAxis::None,
                    NativeKeyboardControl::None,
                    NativePointerButton::None,
                    NativeControllerButton::None,
                    NativeControllerAxis::None,
                    clear_reason(*reason),
                    0.0,
                    0.0,
                    format!("{reason:?}"),
                ),
            };
            native.kind = kind;
            native.edge = edge;
            native.device = device;
            native.channel = channel;
            native.axis = axis;
            native.keyboard = keyboard;
            native.pointer_button = pointer_button;
            native.controller_button = controller_button;
            native.controller_axis = controller_axis;
            native.clear_reason = clear_reason;
            native.x = x;
            native.y = y;
            native.has_position = matches!(
                physical.fact(),
                runtime_input::RuntimeInputFact::PointerPosition(_)
                    | runtime_input::RuntimeInputFact::PointerButton {
                        position: Some(_),
                        ..
                    }
            );
            native.provenance = NativeInputProvenance::Physical;
            native.label = label.into_bytes();
            native
        }
        RuntimeInputEvent::DirectIntent(intent) => {
            let (kind, value_kind, x, y, payload_contract, payload_data) = match intent.value() {
                RuntimeIntentValue::Digital { active } => (
                    NativeInputEventKind::DirectDigital,
                    NativeInputValueKind::Digital,
                    if active { 1.0 } else { 0.0 },
                    0.0,
                    Vec::new(),
                    Vec::new(),
                ),
                RuntimeIntentValue::Axis { value } => (
                    NativeInputEventKind::DirectAxis,
                    NativeInputValueKind::Axis,
                    value.value(),
                    0.0,
                    Vec::new(),
                    Vec::new(),
                ),
                RuntimeIntentValue::ProductPayload { payload } => (
                    NativeInputEventKind::DirectProductPayload,
                    NativeInputValueKind::ProductPayload,
                    0.0,
                    0.0,
                    payload.contract().as_bytes().to_vec(),
                    payload.bytes().to_vec(),
                ),
            };
            let mut native = input_owned(
                intent.sequence(),
                intent.runtime(),
                intent.context().as_str().as_bytes().to_vec(),
            );
            native.kind = kind;
            native.device = NativeInputDevice::Product;
            native.channel = NativeInputChannel::Intent;
            native.value_kind = value_kind;
            native.phase = NativeInputPhase::DirectUi;
            native.provenance = NativeInputProvenance::DirectUi;
            native.x = x;
            native.y = y;
            native.intent = intent.intent().as_bytes().to_vec();
            native.label = native.intent.clone();
            native.payload_contract = payload_contract;
            native.payload_data = payload_data;
            native
        }
    }
}

pub(crate) fn native_intent_event(
    envelope: &RuntimeIntentEnvelope,
    context: &InputContext,
) -> NativeInputOwned {
    let (mapping_id, provenance) = match envelope.provenance() {
        runtime_input::IntentProvenance::Physical { mapping_id } => {
            (mapping_id.as_str(), NativeInputProvenance::Physical)
        }
        runtime_input::IntentProvenance::DirectUi => ("", NativeInputProvenance::DirectUi),
    };
    let (kind, value_kind, x, payload_contract, payload_data) = match envelope.value() {
        RuntimeIntentValue::Digital { active } => (
            match provenance {
                NativeInputProvenance::DirectUi => NativeInputEventKind::DirectDigital,
                _ => NativeInputEventKind::MappedDigital,
            },
            NativeInputValueKind::Digital,
            if active { 1.0 } else { 0.0 },
            Vec::new(),
            Vec::new(),
        ),
        RuntimeIntentValue::Axis { value } => (
            match provenance {
                NativeInputProvenance::DirectUi => NativeInputEventKind::DirectAxis,
                _ => NativeInputEventKind::MappedAxis,
            },
            NativeInputValueKind::Axis,
            value.value(),
            Vec::new(),
            Vec::new(),
        ),
        RuntimeIntentValue::ProductPayload { payload } => (
            match provenance {
                NativeInputProvenance::DirectUi => NativeInputEventKind::DirectProductPayload,
                _ => NativeInputEventKind::MappedProductPayload,
            },
            NativeInputValueKind::ProductPayload,
            0.0,
            payload.contract().as_bytes().to_vec(),
            payload.bytes().to_vec(),
        ),
    };
    let mut native = input_owned(
        envelope.sequence(),
        envelope.runtime(),
        context.as_str().as_bytes().to_vec(),
    );
    native.kind = kind;
    native.device = NativeInputDevice::Product;
    native.channel = NativeInputChannel::Intent;
    native.value_kind = value_kind;
    native.phase = native_input_phase(envelope.phase());
    native.edge = native_input_edge(envelope.phase());
    native.provenance = provenance;
    native.x = x;
    native.mapping_id = mapping_id.as_bytes().to_vec();
    native.intent = envelope.intent().as_bytes().to_vec();
    native.label = if provenance == NativeInputProvenance::DirectUi {
        native.intent.clone()
    } else {
        native.mapping_id.clone()
    };
    native.payload_contract = payload_contract;
    native.payload_data = payload_data;
    native
}

fn input_owned(
    sequence: u64,
    binding: runtime_input::RuntimeInputBinding,
    context: Vec<u8>,
) -> NativeInputOwned {
    NativeInputOwned {
        kind: NativeInputEventKind::Clear,
        edge: NativeInputEdge::None,
        device: NativeInputDevice::Runtime,
        channel: NativeInputChannel::None,
        axis: NativeInputAxis::None,
        keyboard: NativeKeyboardControl::None,
        pointer_button: NativePointerButton::None,
        controller_button: NativeControllerButton::None,
        controller_axis: NativeControllerAxis::None,
        clear_reason: NativeInputClearReason::None,
        value_kind: NativeInputValueKind::None,
        phase: NativeInputPhase::None,
        provenance: NativeInputProvenance::None,
        binding: NativeInputBinding {
            instance_id: binding.instance_id().value(),
            generation: binding.generation().value(),
            control_revision: binding.control_revision().value(),
        },
        sequence,
        x: 0.0,
        y: 0.0,
        has_position: false,
        label: Vec::new(),
        mapping_id: Vec::new(),
        intent: Vec::new(),
        context,
        payload_contract: Vec::new(),
        payload_data: Vec::new(),
    }
}

fn edge_value(edge: runtime_input::PhysicalEdge) -> NativeInputEdge {
    match edge {
        runtime_input::PhysicalEdge::Pressed => NativeInputEdge::Pressed,
        runtime_input::PhysicalEdge::Released => NativeInputEdge::Released,
    }
}

fn native_input_edge(phase: runtime_input::IntentPhase) -> NativeInputEdge {
    match phase {
        runtime_input::IntentPhase::Held => NativeInputEdge::Held,
        runtime_input::IntentPhase::Pressed => NativeInputEdge::Pressed,
        runtime_input::IntentPhase::Released => NativeInputEdge::Released,
        runtime_input::IntentPhase::Axis | runtime_input::IntentPhase::DirectUi => {
            NativeInputEdge::None
        }
    }
}

fn native_input_phase(phase: runtime_input::IntentPhase) -> NativeInputPhase {
    match phase {
        runtime_input::IntentPhase::Held => NativeInputPhase::Held,
        runtime_input::IntentPhase::Pressed => NativeInputPhase::Pressed,
        runtime_input::IntentPhase::Released => NativeInputPhase::Released,
        runtime_input::IntentPhase::Axis => NativeInputPhase::Axis,
        runtime_input::IntentPhase::DirectUi => NativeInputPhase::DirectUi,
    }
}

fn configured_edge(edge: InputEdge) -> NativeInputEdge {
    match edge {
        InputEdge::Held => NativeInputEdge::Held,
        InputEdge::Pressed => NativeInputEdge::Pressed,
        InputEdge::Released => NativeInputEdge::Released,
    }
}

fn input_axis(axis: InputAxis) -> NativeInputAxis {
    match axis {
        InputAxis::X => NativeInputAxis::X,
        InputAxis::Y => NativeInputAxis::Y,
    }
}

fn clear_reason(value: runtime_input::InputClearReason) -> NativeInputClearReason {
    match value {
        runtime_input::InputClearReason::FocusLoss => NativeInputClearReason::FocusLoss,
        runtime_input::InputClearReason::InteractionModeLoss => {
            NativeInputClearReason::InteractionModeLoss
        }
        runtime_input::InputClearReason::PointerLockLoss => NativeInputClearReason::PointerLockLoss,
        runtime_input::InputClearReason::Restart => NativeInputClearReason::Restart,
        runtime_input::InputClearReason::ControlRevisionChange => {
            NativeInputClearReason::ControlRevisionChange
        }
        runtime_input::InputClearReason::Dispose => NativeInputClearReason::Dispose,
        runtime_input::InputClearReason::IngressOverflow => NativeInputClearReason::IngressOverflow,
    }
}
