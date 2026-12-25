use std::{collections::BTreeMap, fmt};

use runtime_lifecycle::{
    RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId, SimulationStep,
};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::CompiledInputIntent;

pub const MAX_DIRECT_INTENT_AXIS_MAGNITUDE: f32 = 1.0;
pub const MAX_CONTROLLER_AXIS_MAGNITUDE: f32 = 1.0;
pub const MAX_CONTROLLER_BUTTON_VALUE: f32 = 1.0;

/// The retained host-neutral direct input value vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum IntentValueKind {
    Digital,
    Axis,
    ProductPayload,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InputEdge {
    Held,
    Pressed,
    Released,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum KeyboardControl {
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
    #[serde(rename = "digit-0")]
    Digit0,
    #[serde(rename = "digit-1")]
    Digit1,
    #[serde(rename = "digit-2")]
    Digit2,
    #[serde(rename = "digit-3")]
    Digit3,
    #[serde(rename = "digit-4")]
    Digit4,
    #[serde(rename = "digit-5")]
    Digit5,
    #[serde(rename = "digit-6")]
    Digit6,
    #[serde(rename = "digit-7")]
    Digit7,
    #[serde(rename = "digit-8")]
    Digit8,
    #[serde(rename = "digit-9")]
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
    #[serde(rename = "numpad-0")]
    Numpad0,
    #[serde(rename = "numpad-1")]
    Numpad1,
    #[serde(rename = "numpad-2")]
    Numpad2,
    #[serde(rename = "numpad-3")]
    Numpad3,
    #[serde(rename = "numpad-4")]
    Numpad4,
    #[serde(rename = "numpad-5")]
    Numpad5,
    #[serde(rename = "numpad-6")]
    Numpad6,
    #[serde(rename = "numpad-7")]
    Numpad7,
    #[serde(rename = "numpad-8")]
    Numpad8,
    #[serde(rename = "numpad-9")]
    Numpad9,
    NumpadAdd,
    NumpadSubtract,
    NumpadMultiply,
    NumpadDivide,
    NumpadDecimal,
    NumpadEnter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum PointerButton {
    Primary,
    Secondary,
    Middle,
    /// The mouse's side buttons.
    Back,
    Forward,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InputAxis {
    X,
    Y,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum ControllerButton {
    #[serde(rename = "button-0")]
    Button0,
    #[serde(rename = "button-1")]
    Button1,
    #[serde(rename = "button-2")]
    Button2,
    #[serde(rename = "button-3")]
    Button3,
    #[serde(rename = "button-4")]
    Button4,
    #[serde(rename = "button-5")]
    Button5,
    #[serde(rename = "button-6")]
    Button6,
    #[serde(rename = "button-7")]
    Button7,
    #[serde(rename = "button-8")]
    Button8,
    #[serde(rename = "button-9")]
    Button9,
    #[serde(rename = "button-10")]
    Button10,
    #[serde(rename = "button-11")]
    Button11,
    #[serde(rename = "button-12")]
    Button12,
    #[serde(rename = "button-13")]
    Button13,
    #[serde(rename = "button-14")]
    Button14,
    #[serde(rename = "button-15")]
    Button15,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum ControllerAxis {
    #[serde(rename = "axis-0")]
    Axis0,
    #[serde(rename = "axis-1")]
    Axis1,
    #[serde(rename = "axis-2")]
    Axis2,
    #[serde(rename = "axis-3")]
    Axis3,
}

/// Instance/generation/control correlation supplied by the explicit product
/// runtime. It has no global registry or generated identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "[u64; 3]", into = "[u64; 3]")]
pub struct RuntimeInputBinding {
    instance_id: RuntimeInstanceId,
    generation: RuntimeGeneration,
    control_revision: RuntimeControlRevision,
}

impl From<RuntimeInputBinding> for [u64; 3] {
    fn from(binding: RuntimeInputBinding) -> Self {
        [
            binding.instance_id.value(),
            binding.generation.value(),
            binding.control_revision.value(),
        ]
    }
}

impl From<[u64; 3]> for RuntimeInputBinding {
    fn from([instance, generation, control]: [u64; 3]) -> Self {
        Self::new(
            RuntimeInstanceId::new(instance),
            RuntimeGeneration::new(generation),
            RuntimeControlRevision::new(control),
        )
    }
}

impl RuntimeInputBinding {
    pub const fn new(
        instance_id: RuntimeInstanceId,
        generation: RuntimeGeneration,
        control_revision: RuntimeControlRevision,
    ) -> Self {
        Self {
            instance_id,
            generation,
            control_revision,
        }
    }

    pub const fn instance_id(self) -> RuntimeInstanceId {
        self.instance_id
    }
    pub const fn generation(self) -> RuntimeGeneration {
        self.generation
    }
    pub const fn control_revision(self) -> RuntimeControlRevision {
        self.control_revision
    }
}

/// Parses the exact u64 wire vocabulary used by TypeScript/browser hosts.
/// Decimal strings avoid JavaScript's unsafe integer range and reject aliases.
pub fn parse_canonical_u64(value: &str) -> Result<u64, RuntimeInputError> {
    if value.is_empty()
        || (value.len() > 1 && value.starts_with('0'))
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(RuntimeInputError::NonCanonicalWireInteger);
    }
    value
        .parse::<u64>()
        .map_err(|_| RuntimeInputError::NonCanonicalWireInteger)
}

/// Product-defined input context. It is not a browser focus object.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct InputContext(String);

impl InputContext {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A finite value supplied by normalized physical facts or direct UI intent
/// claims. Axis policy (deadzone, sensitivity, aggregation) stays with the
/// host or downstream product rather than this lane.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AxisValue(f32);

/// A cursor position on the presentation surface (the Engine canvas or
/// window): normalized and bottom-left based like a camera viewport. A
/// release outside the surface lies outside 0..1.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PointerPosition {
    pub x: AxisValue,
    pub y: AxisValue,
}

impl AxisValue {
    pub fn new(value: f32) -> Result<Self, RuntimeInputError> {
        if !value.is_finite() {
            return Err(RuntimeInputError::InvalidAxisValue);
        }
        // Make the single representable neutral fact deterministic across
        // hosts: IEEE -0.0 carries a distinct bit pattern despite equality.
        Ok(Self(if value == 0.0 { 0.0 } else { value }))
    }

    pub const fn value(self) -> f32 {
        self.0
    }

    fn clamped(self, minimum: f32, maximum: f32) -> Self {
        Self(self.0.clamp(minimum, maximum))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PhysicalEdge {
    Pressed,
    Released,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputClearReason {
    FocusLoss,
    InteractionModeLoss,
    PointerLockLoss,
    Restart,
    ControlRevisionChange,
    Dispose,
    IngressOverflow,
}

/// Host-neutral physical observation. The browser adapter performs DOM
/// conversion before constructing one of these values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RuntimeInputFact {
    Key {
        code: KeyboardControl,
        edge: PhysicalEdge,
    },
    /// `position` is where the cursor was, when the pointer is not locked.
    PointerButton {
        button: PointerButton,
        edge: PhysicalEdge,
        position: Option<PointerPosition>,
    },
    PointerDelta {
        x: AxisValue,
        y: AxisValue,
    },
    /// The cursor moved while the pointer is not locked.
    PointerPosition(PointerPosition),
    Wheel {
        x: AxisValue,
        y: AxisValue,
    },
    ControllerButton {
        button: ControllerButton,
        edge: PhysicalEdge,
    },
    ControllerAxis {
        axis: ControllerAxis,
        value: AxisValue,
    },
    ControllerButtonValue {
        button: ControllerButton,
        value: AxisValue,
    },
    Clear {
        reason: InputClearReason,
    },
}

/// One ordered raw physical ingress. `sequence` is transport-neutral u64; its
/// browser wire representation is required to use [`parse_canonical_u64`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RuntimeInputIngress {
    runtime: RuntimeInputBinding,
    sequence: u64,
    context: InputContext,
    fact: RuntimeInputFact,
}

impl RuntimeInputIngress {
    pub fn new(
        runtime: RuntimeInputBinding,
        sequence: u64,
        context: InputContext,
        fact: RuntimeInputFact,
    ) -> Self {
        // A stick or trigger past its range (a driver's 1.0000001) is
        // saturated once here, so the lane and the raw event a product
        // receives carry the same value.
        let fact = match fact {
            RuntimeInputFact::ControllerAxis { axis, value } => RuntimeInputFact::ControllerAxis {
                axis,
                value: value.clamped(
                    -MAX_CONTROLLER_AXIS_MAGNITUDE,
                    MAX_CONTROLLER_AXIS_MAGNITUDE,
                ),
            },
            RuntimeInputFact::ControllerButtonValue { button, value } => {
                RuntimeInputFact::ControllerButtonValue {
                    button,
                    value: value.clamped(0.0, MAX_CONTROLLER_BUTTON_VALUE),
                }
            }
            fact => fact,
        };
        Self {
            runtime,
            sequence,
            context,
            fact,
        }
    }
    pub const fn runtime(&self) -> RuntimeInputBinding {
        self.runtime
    }
    pub const fn sequence(&self) -> u64 {
        self.sequence
    }
    pub fn context(&self) -> &InputContext {
        &self.context
    }
    pub fn fact(&self) -> &RuntimeInputFact {
        &self.fact
    }
}

/// The only direct UI claim vocabulary. It is admitted against the same
/// product intent descriptors as physical mappings before it enters the lane.
/// Plain JSON provided by a direct product UI claim. Its contract is
/// later matched with the descriptor-owned contract before it can reach a
/// Product Runtime Adapter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    from = "(String, serde_json::Value)",
    into = "(String, serde_json::Value)"
)]
pub struct RuntimeProductPayload {
    contract: String,
    data: serde_json::Value,
    bytes: Vec<u8>,
}

impl From<RuntimeProductPayload> for (String, serde_json::Value) {
    fn from(payload: RuntimeProductPayload) -> Self {
        (payload.contract, payload.data)
    }
}

impl From<(String, serde_json::Value)> for RuntimeProductPayload {
    fn from((contract, data): (String, serde_json::Value)) -> Self {
        Self::new(contract, data)
    }
}

impl RuntimeProductPayload {
    pub fn new(contract: impl Into<String>, data: serde_json::Value) -> Self {
        let bytes = data.to_string().into_bytes();
        Self {
            contract: contract.into(),
            data,
            bytes,
        }
    }

    pub fn contract(&self) -> &str {
        &self.contract
    }
    pub fn data(&self) -> &serde_json::Value {
        &self.data
    }

    /// Canonical payload bytes retained at direct-claim admission.
    /// Product adapters copy this opaque data; they do not reinterpret it.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// The closed direct UI claim value vocabulary. Product payloads are data only:
/// no callback, command route, host handle, timer, or mutable reference enters
/// this host-neutral lane.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RuntimeIntentValue {
    Digital { active: bool },
    Axis { value: AxisValue },
    ProductPayload { payload: RuntimeProductPayload },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RuntimeDirectIntentClaim {
    runtime: RuntimeInputBinding,
    sequence: u64,
    context: InputContext,
    intent: String,
    value: RuntimeIntentValue,
}

impl RuntimeDirectIntentClaim {
    /// An axis value is saturated to the direct-intent range.
    pub fn new(
        runtime: RuntimeInputBinding,
        sequence: u64,
        context: InputContext,
        intent: impl Into<String>,
        value: RuntimeIntentValue,
    ) -> Self {
        let value = match value {
            RuntimeIntentValue::Axis { value } => RuntimeIntentValue::Axis {
                value: value.clamped(
                    -MAX_DIRECT_INTENT_AXIS_MAGNITUDE,
                    MAX_DIRECT_INTENT_AXIS_MAGNITUDE,
                ),
            },
            value => value,
        };
        Self {
            runtime,
            sequence,
            context,
            intent: intent.into(),
            value,
        }
    }
    pub const fn runtime(&self) -> RuntimeInputBinding {
        self.runtime
    }
    pub const fn sequence(&self) -> u64 {
        self.sequence
    }
    pub fn context(&self) -> &InputContext {
        &self.context
    }
    pub fn intent(&self) -> &str {
        &self.intent
    }
    pub fn value(&self) -> RuntimeIntentValue {
        self.value.clone()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RuntimeInputEvent {
    Physical(RuntimeInputIngress),
    DirectIntent(RuntimeDirectIntentClaim),
}

impl RuntimeInputEvent {
    pub const fn runtime(&self) -> RuntimeInputBinding {
        match self {
            Self::Physical(value) => value.runtime(),
            Self::DirectIntent(value) => value.runtime(),
        }
    }
    pub const fn sequence(&self) -> u64 {
        match self {
            Self::Physical(value) => value.sequence(),
            Self::DirectIntent(value) => value.sequence(),
        }
    }
    pub fn context(&self) -> &InputContext {
        match self {
            Self::Physical(value) => value.context(),
            Self::DirectIntent(value) => value.context(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ButtonSnapshot<T> {
    control: T,
    held: bool,
    pressed: bool,
    released: bool,
}

impl<T: Copy> ButtonSnapshot<T> {
    pub(crate) const fn new(control: T, held: bool, pressed: bool, released: bool) -> Self {
        Self {
            control,
            held,
            pressed,
            released,
        }
    }
    pub const fn control(self) -> T {
        self.control
    }
    pub const fn held(self) -> bool {
        self.held
    }
    pub const fn pressed(self) -> bool {
        self.pressed
    }
    pub const fn released(self) -> bool {
        self.released
    }
}

/// One immutable deterministic observation of all state accumulated before a
/// caller-admitted simulation step. Transient flags and deltas are cleared only
/// after this value is assembled.
#[derive(Debug, Clone, PartialEq)]
pub struct InputFrame {
    runtime: RuntimeInputBinding,
    simulation_step: SimulationStep,
    context: InputContext,
    keyboard: Vec<ButtonSnapshot<KeyboardControl>>,
    pointer_buttons: Vec<ButtonSnapshot<PointerButton>>,
    controller_buttons: Vec<ButtonSnapshot<ControllerButton>>,
    pointer: (AxisValue, AxisValue),
    wheel: (AxisValue, AxisValue),
    controller_axes: BTreeMap<ControllerAxis, AxisValue>,
    controller_button_values: BTreeMap<ControllerButton, AxisValue>,
}

pub(crate) struct InputFrameFacts {
    pub(crate) keyboard: Vec<ButtonSnapshot<KeyboardControl>>,
    pub(crate) pointer_buttons: Vec<ButtonSnapshot<PointerButton>>,
    pub(crate) controller_buttons: Vec<ButtonSnapshot<ControllerButton>>,
    pub(crate) pointer: (AxisValue, AxisValue),
    pub(crate) wheel: (AxisValue, AxisValue),
    pub(crate) controller_axes: BTreeMap<ControllerAxis, AxisValue>,
    pub(crate) controller_button_values: BTreeMap<ControllerButton, AxisValue>,
}

impl InputFrame {
    pub(crate) fn new(
        runtime: RuntimeInputBinding,
        simulation_step: SimulationStep,
        context: InputContext,
        facts: InputFrameFacts,
    ) -> Self {
        Self {
            runtime,
            simulation_step,
            context,
            keyboard: facts.keyboard,
            pointer_buttons: facts.pointer_buttons,
            controller_buttons: facts.controller_buttons,
            pointer: facts.pointer,
            wheel: facts.wheel,
            controller_axes: facts.controller_axes,
            controller_button_values: facts.controller_button_values,
        }
    }
    pub const fn runtime(&self) -> RuntimeInputBinding {
        self.runtime
    }
    pub const fn simulation_step(&self) -> SimulationStep {
        self.simulation_step
    }
    pub fn context(&self) -> &InputContext {
        &self.context
    }
    pub fn keyboard(&self) -> &[ButtonSnapshot<KeyboardControl>] {
        &self.keyboard
    }
    pub fn pointer_buttons(&self) -> &[ButtonSnapshot<PointerButton>] {
        &self.pointer_buttons
    }
    pub fn controller_buttons(&self) -> &[ButtonSnapshot<ControllerButton>] {
        &self.controller_buttons
    }
    pub const fn pointer(&self) -> (AxisValue, AxisValue) {
        self.pointer
    }
    pub const fn wheel(&self) -> (AxisValue, AxisValue) {
        self.wheel
    }
    pub fn controller_axis(&self, axis: ControllerAxis) -> Option<AxisValue> {
        self.controller_axes.get(&axis).copied()
    }
    pub fn controller_button_value(&self, button: ControllerButton) -> Option<AxisValue> {
        self.controller_button_values.get(&button).copied()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntentPhase {
    Held,
    Pressed,
    Released,
    Axis,
    DirectUi,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntentProvenance {
    Physical { mapping_id: String },
    DirectUi,
}

/// Immutable typed output that downstream product code deliberately consumes;
/// the lane never applies a capability, mutates gameplay, or schedules work.
#[derive(Debug, Clone, PartialEq)]
pub struct RuntimeIntentEnvelope {
    runtime: RuntimeInputBinding,
    simulation_step: SimulationStep,
    sequence: u64,
    descriptor: CompiledInputIntent,
    value: RuntimeIntentValue,
    phase: IntentPhase,
    provenance: IntentProvenance,
}

impl RuntimeIntentEnvelope {
    pub(crate) fn new(
        runtime: RuntimeInputBinding,
        simulation_step: SimulationStep,
        sequence: u64,
        descriptor: CompiledInputIntent,
        value: RuntimeIntentValue,
        phase: IntentPhase,
        provenance: IntentProvenance,
    ) -> Self {
        Self {
            runtime,
            simulation_step,
            sequence,
            descriptor,
            value,
            phase,
            provenance,
        }
    }
    pub const fn runtime(&self) -> RuntimeInputBinding {
        self.runtime
    }
    pub const fn simulation_step(&self) -> SimulationStep {
        self.simulation_step
    }
    pub const fn sequence(&self) -> u64 {
        self.sequence
    }
    pub fn intent(&self) -> &str {
        self.descriptor.id()
    }
    /// Linked descriptor readout for caller-owned static dispatch. The lane
    /// does not invoke this capability or turn it into a service route.
    pub fn descriptor(&self) -> &CompiledInputIntent {
        &self.descriptor
    }
    pub fn value(&self) -> RuntimeIntentValue {
        self.value.clone()
    }
    pub const fn phase(&self) -> IntentPhase {
        self.phase
    }
    pub fn provenance(&self) -> &IntentProvenance {
        &self.provenance
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeInputError {
    InvalidAxisValue,
    ProductPayloadContractMismatch,
    NonCanonicalWireInteger,
    WireMalformed,
    SequenceOutOfOrder { expected: u64, received: u64 },
    BindingMismatch,
    InvalidRebindClear,
    DuplicateIntent,
    DuplicateMapping,
    MappingReplacementIntentMismatch,
    DirectIntentPayloadUnsupported,
    UnknownIntent,
    IntentValueKindMismatch,
    Disposed,
    LifecycleValidation,
}

/// Receipt for an ordered input batch whose every non-stale event the lane
/// applied. A batch with a hard error has no receipt: the caller rebinds.
/// `accepted_indices` identifies the entries that callers may forward to a
/// product callback without replaying a safely dropped stale observation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeInputBatchReceipt {
    submitted_count: usize,
    accepted_count: usize,
    dropped_count: usize,
    accepted_through: Option<u64>,
    consumed_through: Option<u64>,
    next_sequence: Option<u64>,
    accepted_indices: Vec<usize>,
}

impl RuntimeInputBatchReceipt {
    pub(crate) fn new(
        submitted_count: usize,
        accepted_count: usize,
        dropped_count: usize,
        accepted_through: Option<u64>,
        consumed_through: Option<u64>,
        next_sequence: Option<u64>,
        accepted_indices: Vec<usize>,
    ) -> Self {
        Self {
            submitted_count,
            accepted_count,
            dropped_count,
            accepted_through,
            consumed_through,
            next_sequence,
            accepted_indices,
        }
    }

    pub const fn submitted_count(&self) -> usize {
        self.submitted_count
    }

    pub const fn accepted_count(&self) -> usize {
        self.accepted_count
    }

    pub const fn dropped_count(&self) -> usize {
        self.dropped_count
    }

    /// Highest sequence accepted by this batch, excluding stale/duplicate
    /// entries. It is absent when the batch contains no newly accepted event.
    pub const fn accepted_through(&self) -> Option<u64> {
        self.accepted_through
    }

    /// Highest sequence observed by this batch, including entries deliberately
    /// dropped as safe stale/duplicates. This is a batch observation frontier;
    /// `next_sequence` is the lane's authoritative follow-up cursor.
    pub const fn consumed_through(&self) -> Option<u64> {
        self.consumed_through
    }

    /// Next sequence which the lane will admit, or `None` after sequence space
    /// is exhausted.
    pub const fn next_sequence(&self) -> Option<u64> {
        self.next_sequence
    }

    /// Indices of entries that changed lane state. The slice is borrowed from
    /// the receipt and has no ownership of the submitted events.
    pub fn accepted_indices(&self) -> &[usize] {
        &self.accepted_indices
    }
}

impl fmt::Display for RuntimeInputError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "runtime input error: {self:?}")
    }
}
impl std::error::Error for RuntimeInputError {}
