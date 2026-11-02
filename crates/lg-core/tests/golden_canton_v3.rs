//! The golden vectors (scenarios MSG-03, SIG-06): the ones wallet-backend's
//! `test_signed_batch_intent.py` shares with C8's `TestSignedBatch.daml`, which
//! verifies them on-ledger. If these pass, our bytes are the ledger's bytes
//! (BUILD_README §3.3, rule 6). Compare messages; verify signatures; never compare
//! signature bytes.
//!
//! File: tests/golden/canton_v3/vectors.json (format: that folder's README.md).

#![allow(clippy::unwrap_used, missing_docs)]

use lg_core::canton_v3::{
    AgentPublicKey, AgentSignature, ExpiryMicros, Instrument, InstrumentId, Memo, Nonce, PartyId,
    PaymentFields, RegistrationId, SignedFee, SignedFees, canonical_message,
};
use lg_core::{Amount, Decimals, PositiveAmount};
use serde::Deserialize;

#[derive(Deserialize)]
struct File {
    public_key_der_hex: String,
    decimal_cases: Vec<DecimalCase>,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct DecimalCase {
    input: String,
    show: Option<String>,
    refused: Option<bool>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    fields: Fields,
    expected_message: Option<String>,
    signature_der_hex: Option<String>,
    must_verify: Option<bool>,
}

#[derive(Deserialize)]
struct Fields {
    sender: String,
    provider: String,
    registration_id: String,
    receiver: String,
    amount: String,
    instrument_admin: String,
    instrument_id: String,
    decimals: u8,
    fees: Vec<Fee>,
    nonce: u64,
    expiry_micros: i64,
    memo: String,
}

#[derive(Deserialize)]
struct Fee {
    admin: String,
    id: String,
    decimals: u8,
    amount: String,
}

fn load() -> File {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/golden/canton_v3/vectors.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn instrument(admin: &str, id: &str, decimals: u8) -> Instrument {
    Instrument::new(
        PartyId::new(admin).unwrap(),
        InstrumentId::new(id).unwrap(),
        Decimals::new(decimals).unwrap(),
    )
    .unwrap()
}

fn payment(f: &Fields) -> PaymentFields {
    let inst = instrument(&f.instrument_admin, &f.instrument_id, f.decimals);
    let fees = f
        .fees
        .iter()
        .map(|fee| {
            let fi = instrument(&fee.admin, &fee.id, fee.decimals);
            let amount = Amount::parse(&fee.amount, fi.decimals()).unwrap();
            SignedFee {
                instrument: fi,
                amount,
            }
        })
        .collect();
    PaymentFields {
        sender: PartyId::new(f.sender.as_str()).unwrap(),
        provider: PartyId::new(f.provider.as_str()).unwrap(),
        registration_id: RegistrationId::new(f.registration_id.as_str()).unwrap(),
        receiver: PartyId::new(f.receiver.as_str()).unwrap(),
        amount: PositiveAmount::new(Amount::parse(&f.amount, inst.decimals()).unwrap()).unwrap(),
        instrument: inst,
        fees: SignedFees::new(fees).unwrap(),
        nonce: Nonce::new(f.nonce).unwrap(),
        expiry: ExpiryMicros::new(f.expiry_micros).unwrap(),
        memo: Memo::new(f.memo.as_str()).unwrap(),
    }
}

#[test]
fn msg_03_golden_messages_match_the_daml() {
    let file = load();
    let with_messages: Vec<_> = file
        .cases
        .iter()
        .filter(|c| c.expected_message.is_some())
        .collect();
    assert!(
        with_messages.len() >= 3,
        "expected message vectors are missing"
    );
    for case in with_messages {
        let message = canonical_message(&payment(&case.fields));
        assert_eq!(
            Some(&message),
            case.expected_message.as_ref(),
            "{}: message differs from the Daml",
            case.name
        );
    }
}

#[test]
fn msg_03_golden_decimals_render_like_daml_show() {
    let file = load();
    for case in &file.decimal_cases {
        let parsed = Amount::parse(&case.input, Decimals::DAML_DECIMAL);
        match (&case.show, case.refused) {
            (Some(show), _) => {
                assert_eq!(
                    &parsed.unwrap().to_daml_show(Decimals::DAML_DECIMAL),
                    show,
                    "{}",
                    case.input
                )
            }
            (None, Some(true)) => assert!(parsed.is_err(), "{} should be refused", case.input),
            _ => panic!("decimal case {} has neither show nor refused", case.input),
        }
    }
}

#[test]
fn sig_06_golden_signatures_verify_exactly_as_on_ledger() {
    let file = load();
    let key = AgentPublicKey::from_der_hex(&file.public_key_der_hex).unwrap();
    assert_eq!(
        key.to_der_hex(),
        file.public_key_der_hex,
        "key encoding differs from C8's"
    );
    let signed: Vec<_> = file
        .cases
        .iter()
        .filter(|c| c.signature_der_hex.is_some())
        .collect();
    assert!(signed.iter().any(|c| c.must_verify == Some(true)));
    assert!(signed.iter().any(|c| c.must_verify == Some(false)));
    for case in signed {
        let message = canonical_message(&payment(&case.fields));
        let signature =
            AgentSignature::from_der_hex(case.signature_der_hex.as_deref().unwrap()).unwrap();
        assert_eq!(
            key.verify(message.as_bytes(), &signature).is_ok(),
            case.must_verify.unwrap(),
            "{}",
            case.name
        );
    }
}
