use super::*;
use runtime_lifecycle::{RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId};

fn binding(instance: u64) -> RuntimeUiRuntimeBinding {
    RuntimeUiRuntimeBinding::new(
        RuntimeInstanceId::new(instance),
        RuntimeGeneration::new(1),
        RuntimeControlRevision::new(1),
    )
}

fn envelope(stream: &str, value: serde_json::Value) -> RuntimeUiProjectionEnvelope {
    RuntimeUiProjectionEnvelope::new(binding(33), 0, 5, stream, "stealth.ui.snapshot.v1", value)
}

#[test]
fn envelope_encodes_the_fixture_wire_shape() {
    let envelope = envelope(
        "stealth.hud",
        serde_json::json!({
            "selected": "target-1",
            "alerts": 2,
        }),
    );
    let encoded = String::from_utf8(envelope.encode_json().expect("wire")).expect("utf-8");
    assert_eq!(
        encoded,
        include_str!("../../../../fixtures/runtime-ui/stealth.ui-projection.json").trim()
    );
}

#[test]
fn deserialize_rejects_unknown_fields_and_integers_it_cannot_read() {
    let decode = |text: &str| serde_json::from_str::<RuntimeUiProjectionEnvelope>(text);
    let valid = r#"{"runtime":{"instanceId":"33","generation":"1","controlRevision":"1"},"sequence":"0","update":"5","stream":"stealth.hud","contract":"stealth.ui.snapshot.v1","value":{}}"#;
    assert!(decode(valid).is_ok());
    assert!(decode(&valid.replace(r#""value":{}"#, r#""value":{},"extra":true"#)).is_err());
    assert!(decode(&valid.replace(r#""instanceId":"33""#, r#""instanceId":"x33""#)).is_err());
}
