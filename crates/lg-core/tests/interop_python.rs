//! lg-core against an independent implementation: Python's `cryptography`
//! (scenarios SIG-02, SIG-03, SIG-05). The vectors in
//! tests/golden/canton_v3/python_interop.json are made by
//! tools/interop/python_reference.py. They are not the golden vectors (see
//! golden_canton_v3.rs): they check keys and signatures, not the message format.

#![allow(clippy::unwrap_used, missing_docs)]

use lg_core::canton_v3::{AgentPublicKey, AgentSignature};
use serde::Deserialize;

#[derive(Deserialize)]
struct File {
    public_key_der_hex: String,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    message: String,
    signature_der_hex: String,
    high_s: bool,
}

fn load() -> File {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/golden/canton_v3/python_interop.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn sig_05_public_key_der_matches_python_byte_for_byte() {
    let file = load();
    let key = AgentPublicKey::from_der_hex(&file.public_key_der_hex).unwrap();
    assert_eq!(key.to_der_hex(), file.public_key_der_hex);
}

#[test]
fn sig_02_every_python_signature_verifies_including_high_s() {
    let file = load();
    let key = AgentPublicKey::from_der_hex(&file.public_key_der_hex).unwrap();
    assert!(
        file.cases.iter().any(|c| c.high_s),
        "vectors must include high-s cases"
    );
    assert!(
        file.cases.iter().any(|c| !c.high_s),
        "vectors must include low-s cases"
    );
    for case in &file.cases {
        let signature = AgentSignature::from_der_hex(&case.signature_der_hex).unwrap();
        assert_eq!(signature.is_low_s(), !case.high_s);
        key.verify(case.message.as_bytes(), &signature)
            .unwrap_or_else(|e| panic!("high_s={}: {e}", case.high_s));
    }
}

#[test]
fn sig_03_python_signatures_fail_on_a_changed_message() {
    let file = load();
    let key = AgentPublicKey::from_der_hex(&file.public_key_der_hex).unwrap();
    for case in &file.cases {
        let signature = AgentSignature::from_der_hex(&case.signature_der_hex).unwrap();
        let changed = format!("{}.", case.message);
        assert!(key.verify(changed.as_bytes(), &signature).is_err());
    }
}
