use super::*;
use csharp_engine_services::CsharpEngineServicesError;

#[derive(Clone, Debug)]
pub struct CsharpProductRuntimeError {
    code: &'static str,
    detail: String,
}

impl CsharpProductRuntimeError {
    pub fn new(code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }

    pub const fn code(&self) -> &'static str {
        self.code
    }

    pub fn detail(&self) -> &str {
        &self.detail
    }
}

impl std::fmt::Display for CsharpProductRuntimeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code, self.detail)
    }
}

impl std::error::Error for CsharpProductRuntimeError {}

impl From<CsharpEngineServicesError> for CsharpProductRuntimeError {
    fn from(error: CsharpEngineServicesError) -> Self {
        Self::new(error.code(), error.detail().to_owned())
    }
}

impl From<CsharpProductRuntimeError> for ProductHostRuntimeError {
    fn from(error: CsharpProductRuntimeError) -> Self {
        ProductHostRuntimeError::new(error.code, error.detail)
    }
}

pub(crate) fn input_error(error: runtime_input::RuntimeInputError) -> CsharpProductRuntimeError {
    CsharpProductRuntimeError::new("CSHARP_INPUT_ADMISSION", error.to_string())
}

pub(crate) fn lifecycle_error(
    error: runtime_lifecycle::RuntimeLifecycleError,
) -> CsharpProductRuntimeError {
    CsharpProductRuntimeError::new(lifecycle_error_code(&error), error.to_string())
}

pub(crate) fn lifecycle_runtime_error(
    error: runtime_lifecycle::RuntimeLifecycleError,
) -> ProductHostRuntimeError {
    ProductHostRuntimeError::new_not_applied(lifecycle_error_code(&error), error.to_string())
}

fn lifecycle_error_code(error: &runtime_lifecycle::RuntimeLifecycleError) -> &'static str {
    use runtime_lifecycle::RuntimeLifecycleError;

    match error {
        RuntimeLifecycleError::WrongState { .. } => "CSHARP_LIFECYCLE_WRONG_STATE",
        RuntimeLifecycleError::ClockRegression { .. } => "CSHARP_LIFECYCLE_CLOCK_REGRESSION",
        RuntimeLifecycleError::StaleToken { .. } => "CSHARP_LIFECYCLE_STALE_TOKEN",
        RuntimeLifecycleError::ForeignInstance { .. } => "CSHARP_LIFECYCLE_FOREIGN_INSTANCE",
        RuntimeLifecycleError::WrongPhaseToken { .. } => "CSHARP_LIFECYCLE_WRONG_PHASE_TOKEN",
        RuntimeLifecycleError::UnknownSimulationStep { .. } => {
            "CSHARP_LIFECYCLE_UNKNOWN_SIMULATION_STEP"
        }
        RuntimeLifecycleError::GameplayAdvanceWithoutRate => {
            "CSHARP_LIFECYCLE_GAMEPLAY_ADVANCE_WITHOUT_RATE"
        }
    }
}

pub(crate) fn input_error_code(error: &runtime_input::RuntimeInputError) -> &'static str {
    use runtime_input::RuntimeInputError;

    match error {
        RuntimeInputError::InvalidAxisValue => "CSHARP_INPUT_INVALID_AXIS_VALUE",
        RuntimeInputError::ProductPayloadContractMismatch => {
            "CSHARP_INPUT_PRODUCT_PAYLOAD_CONTRACT_MISMATCH"
        }
        RuntimeInputError::NonCanonicalWireInteger => "CSHARP_INPUT_NON_CANONICAL_WIRE_INTEGER",
        RuntimeInputError::WireMalformed => "CSHARP_INPUT_WIRE_MALFORMED",
        RuntimeInputError::SequenceOutOfOrder { .. } => "CSHARP_INPUT_SEQUENCE_OUT_OF_ORDER",
        RuntimeInputError::BindingMismatch => "CSHARP_INPUT_BINDING_MISMATCH",
        RuntimeInputError::InvalidRebindClear => "CSHARP_INPUT_INVALID_REBIND_CLEAR",
        RuntimeInputError::DuplicateIntent => "CSHARP_INPUT_DUPLICATE_INTENT",
        RuntimeInputError::DuplicateMapping => "CSHARP_INPUT_DUPLICATE_MAPPING",
        RuntimeInputError::MappingReplacementIntentMismatch => {
            "CSHARP_INPUT_MAPPING_REPLACEMENT_INTENT_MISMATCH"
        }
        RuntimeInputError::DirectIntentPayloadUnsupported => {
            "CSHARP_INPUT_DIRECT_INTENT_PAYLOAD_UNSUPPORTED"
        }
        RuntimeInputError::UnknownIntent => "CSHARP_INPUT_UNKNOWN_INTENT",
        RuntimeInputError::IntentValueKindMismatch => "CSHARP_INPUT_INTENT_VALUE_KIND_MISMATCH",
        RuntimeInputError::Disposed => "CSHARP_INPUT_DISPOSED",
        RuntimeInputError::LifecycleValidation => "CSHARP_INPUT_LIFECYCLE_VALIDATION",
    }
}
