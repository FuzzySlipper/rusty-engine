use std::fmt;

use runtime_lifecycle::{
    RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId, RuntimeLifecycle,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

/// Typed lifecycle identity retained by one UI projection envelope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RuntimeUiRuntimeBinding {
    instance_id: RuntimeInstanceId,
    generation: RuntimeGeneration,
    control_revision: RuntimeControlRevision,
}

impl RuntimeUiRuntimeBinding {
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

impl From<&RuntimeLifecycle> for RuntimeUiRuntimeBinding {
    fn from(lifecycle: &RuntimeLifecycle) -> Self {
        Self::new(
            lifecycle.instance_id(),
            lifecycle.generation(),
            lifecycle.control_revision(),
        )
    }
}

/// An owned, validated UI projection transport envelope.
///
/// The fields are private and there are no mutating accessors. Use
/// [`Self::encode_json`] to obtain the strict host wire shape.
#[derive(Debug, Clone, PartialEq)]
pub struct RuntimeUiProjectionEnvelope {
    runtime: RuntimeUiRuntimeBinding,
    sequence: u64,
    update: u64,
    stream: String,
    contract: String,
    value: Value,
}

impl RuntimeUiProjectionEnvelope {
    /// Creates one envelope from typed runtime facts and an owned JSON value,
    /// taken as given. The sequence numbers the change on its stream, and
    /// `update` the product call that published it, as the pictures drawn
    /// after that call are numbered.
    pub fn new(
        runtime: RuntimeUiRuntimeBinding,
        sequence: u64,
        update: u64,
        stream: impl Into<String>,
        contract: impl Into<String>,
        value: Value,
    ) -> Self {
        Self {
            runtime,
            sequence,
            update,
            stream: stream.into(),
            contract: contract.into(),
            value,
        }
    }

    pub const fn runtime(&self) -> RuntimeUiRuntimeBinding {
        self.runtime
    }

    /// Rebinds an already admitted projection to a newer Engine lifecycle
    /// identity without changing its copied product payload or stream state.
    ///
    /// This is for Engine-owned staging when a callback runs before a
    /// lifecycle action commits. `RuntimeUiRuntimeBinding` is already typed.
    pub fn rebind_runtime(&mut self, runtime: RuntimeUiRuntimeBinding) {
        self.runtime = runtime;
    }

    pub fn with_runtime(mut self, runtime: RuntimeUiRuntimeBinding) -> Self {
        self.rebind_runtime(runtime);
        self
    }

    pub const fn sequence(&self) -> u64 {
        self.sequence
    }

    pub fn stream(&self) -> &str {
        &self.stream
    }

    pub fn contract(&self) -> &str {
        &self.contract
    }

    /// Returns an immutable view of the copied product DTO JSON.
    pub fn value(&self) -> &Value {
        &self.value
    }

    pub fn into_value(self) -> Value {
        self.value
    }

    /// Encodes the strict compact wire envelope. Runtime identifiers and the
    /// sequence are decimal strings so JavaScript cannot lose u64 precision.
    pub fn encode_json(&self) -> Result<Vec<u8>, RuntimeUiProjectionError> {
        self.encoded_bytes()
    }

    fn encoded_bytes(&self) -> Result<Vec<u8>, RuntimeUiProjectionError> {
        serde_json::to_vec(self).map_err(|_| RuntimeUiProjectionError::WireEncoding)
    }
}

/// Failures to encode or read the wire envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeUiProjectionError {
    /// A runtime identifier or the sequence is not a decimal u64.
    WireInteger {
        field: &'static str,
    },
    WireEncoding,
}

impl fmt::Display for RuntimeUiProjectionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "runtime UI projection rejected: {self:?}")
    }
}

impl std::error::Error for RuntimeUiProjectionError {}

/// The wire shape of a UI projection envelope: what the browser host
/// receives and passes to the mounted product UI.
#[derive(Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(rename = "RuntimeUiProjectionEnvelope")]
pub struct RuntimeUiProjectionWire {
    runtime: RuntimeUiRuntimeWire,
    /// Canonical decimal u64 the Engine assigns, advancing with each change
    /// published on the stream.
    sequence: String,
    /// Canonical decimal u64: the update that published this value. The
    /// projection's `shown` tells when a picture of it is on screen.
    update: String,
    stream: String,
    /// The product's projection contract identity.
    contract: String,
    /// The product-owned projection value.
    value: Value,
}

/// The runtime binding a projection belongs to, as canonical decimal text.
#[derive(Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeUiRuntimeWire {
    instance_id: String,
    generation: String,
    control_revision: String,
}

impl Serialize for RuntimeUiProjectionEnvelope {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut wire = serializer.serialize_struct("RuntimeUiProjectionWire", 6)?;
        wire.serialize_field(
            "runtime",
            &RuntimeUiRuntimeWire {
                instance_id: self.runtime.instance_id().value().to_string(),
                generation: self.runtime.generation().value().to_string(),
                control_revision: self.runtime.control_revision().value().to_string(),
            },
        )?;
        wire.serialize_field("sequence", &self.sequence.to_string())?;
        wire.serialize_field("update", &self.update.to_string())?;
        wire.serialize_field("stream", &self.stream)?;
        wire.serialize_field("contract", &self.contract)?;
        wire.serialize_field("value", &self.value)?;
        wire.end()
    }
}

impl<'de> Deserialize<'de> for RuntimeUiProjectionEnvelope {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        RuntimeUiProjectionWire::deserialize(deserializer)?
            .into_envelope()
            .map_err(serde::de::Error::custom)
    }
}

impl RuntimeUiProjectionWire {
    fn into_envelope(self) -> Result<RuntimeUiProjectionEnvelope, RuntimeUiProjectionError> {
        let runtime = RuntimeUiRuntimeBinding::new(
            RuntimeInstanceId::new(parse_u64("runtime.instanceId", &self.runtime.instance_id)?),
            RuntimeGeneration::new(parse_u64("runtime.generation", &self.runtime.generation)?),
            RuntimeControlRevision::new(parse_u64(
                "runtime.controlRevision",
                &self.runtime.control_revision,
            )?),
        );
        let sequence = parse_u64("sequence", &self.sequence)?;
        let update = parse_u64("update", &self.update)?;
        Ok(RuntimeUiProjectionEnvelope::new(
            runtime,
            sequence,
            update,
            self.stream,
            self.contract,
            self.value,
        ))
    }
}

/// The Engine writes these as canonical decimal text, and reads them as it
/// wrote them.
fn parse_u64(field: &'static str, value: &str) -> Result<u64, RuntimeUiProjectionError> {
    value
        .parse::<u64>()
        .map_err(|_| RuntimeUiProjectionError::WireInteger { field })
}
