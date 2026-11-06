//! `lg/request/v1` against vectors from an independent implementation (Python's
//! `cryptography`, `tools/interop/request_v1_vectors.py`): scenario REQ-02.
//! Messages must match byte for byte; signatures must verify exactly when expected.

#![allow(clippy::unwrap_used, missing_docs)]

use lg_core::canton_v3::{AgentPublicKey, AgentSignature};
use lg_core::request_v1::{RequestError, RequestFields, canonical_message, verify};
use serde_json::Value;

const VECTORS: &str = include_str!("../../../tests/golden/lg_request_v1/vectors.json");

fn fields(case: &Value) -> Result<RequestFields, RequestError> {
    RequestFields::new(
        case["registration_id"].as_str().unwrap(),
        case["timestamp"].as_u64().unwrap(),
        case["nonce"].as_str().unwrap(),
        case["method"].as_str().unwrap(),
        case["path"].as_str().unwrap(),
        &hex::decode(case["body_hex"].as_str().unwrap()).unwrap(),
    )
}

#[test]
fn req_02_messages_match_and_independent_signatures_verify_exactly_when_they_should() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let key =
        AgentPublicKey::from_der_hex(vectors["public_key_der_hex"].as_str().unwrap()).unwrap();

    let cases = vectors["cases"].as_array().unwrap();
    assert!(cases.len() >= 6);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let fields = fields(case).unwrap();
        assert_eq!(
            canonical_message(&fields),
            case["expected_message"].as_str().unwrap(),
            "{name}"
        );
        let signature =
            AgentSignature::from_der_hex(case["signature_der_hex"].as_str().unwrap()).unwrap();
        assert_eq!(
            verify(&fields, &key, &signature).is_ok(),
            case["must_verify"].as_bool().unwrap(),
            "{name}"
        );
    }

    let refused = vectors["refused"].as_array().unwrap();
    assert!(refused.len() >= 9);
    for case in refused {
        assert!(fields(case).is_err(), "{}", case["name"]);
    }
}
