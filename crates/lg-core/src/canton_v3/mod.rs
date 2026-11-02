//! C8's signed-batch v3 payment message and its signature (BUILD_README §3.3).
//!
//! ```text
//! c8/signed-batch/v3|sender|provider|registration_id|receiver|amount|instrument_admin|instrument_id|fees|nonce|expiry_micros|memo
//! ```
//!
//! The agent signs the UTF-8 bytes of that string with ECDSA over secp256k1, hashing
//! with SHA-256. Amounts are rendered like Daml's `show @Decimal`; `fees` is a list,
//! each fee `admin:id:amount`, joined by `,` (empty when there are none). The message
//! must match `Cantor8.SignedBatch.canonicalIntentMessage` byte for byte, so the golden
//! vectors in `tests/golden/canton_v3/` (shared by wallet-backend and C8's
//! `TestSignedBatch.daml`) have the final word.
//!
//! - [`fields`]: the typed fields; building them is where input is checked.
//! - [`keys`]: public keys and signatures, read from DER hex.
//! - `signer`: agent-side signing, only with the `signer` feature.

pub mod fields;
pub mod keys;
#[cfg(any(test, feature = "signer"))]
pub mod signer;

pub use fields::{
    ExpiryMicros, FieldError, Instrument, InstrumentId, Memo, Nonce, PartyId, PaymentFields,
    RegistrationId, SignedFee, SignedFees,
};
pub use keys::{AgentPublicKey, AgentSignature, KeyError};
#[cfg(any(test, feature = "signer"))]
pub use signer::AgentSigningKey;

use crate::scheme::{SchemeId, SigningScheme, VerifyError};

/// The first field of every v3 payment message.
pub const PREFIX: &str = "c8/signed-batch/v3";

/// The separator between fields.
pub const SEPARATOR: char = '|';

/// Builds the canonical v3 message. Cannot fail: [`PaymentFields`] is always valid.
pub fn canonical_message(p: &PaymentFields) -> String {
    let decimals = p.instrument.decimals();
    [
        PREFIX,
        p.sender.as_str(),
        p.provider.as_str(),
        p.registration_id.as_str(),
        p.receiver.as_str(),
        &p.amount.get().to_daml_show(decimals),
        p.instrument.admin().as_str(),
        p.instrument.id().as_str(),
        &p.fees.render(),
        &p.nonce.get().to_string(),
        &p.expiry.get().to_string(),
        p.memo.as_str(),
    ]
    .join("|")
}

/// The Canton v3 signing scheme.
#[derive(Debug, Clone, Copy)]
pub struct CantonV3;

impl SigningScheme for CantonV3 {
    type Payment = PaymentFields;
    type AgentKey = AgentPublicKey;
    type Signature = AgentSignature;
    const ID: SchemeId = SchemeId::CantonV3;

    fn signing_input(payment: &PaymentFields) -> Vec<u8> {
        canonical_message(payment).into_bytes()
    }

    fn verify(
        key: &AgentPublicKey,
        payment: &PaymentFields,
        signature: &AgentSignature,
    ) -> Result<(), VerifyError> {
        key.verify(&Self::signing_input(payment), signature)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::amount::{Amount, Decimals, PositiveAmount};
    use k256::ecdsa::Signature;

    /// A fixed test key, shared with tools/interop/python_reference.py. Tests only.
    const TEST_SECRET: [u8; 32] = [7u8; 32];

    fn key() -> AgentSigningKey {
        AgentSigningKey::from_bytes(&TEST_SECRET).unwrap()
    }

    fn payment() -> PaymentFields {
        let d = Decimals::DAML_DECIMAL;
        let cc = Instrument::new(
            PartyId::new("dso::1220dddd").unwrap(),
            InstrumentId::new("Amulet").unwrap(),
            d,
        )
        .unwrap();
        PaymentFields {
            sender: PartyId::new("org-1::1220aaaa").unwrap(),
            provider: PartyId::new("c8-validator::1220bbbb").unwrap(),
            registration_id: RegistrationId::new("reg-0001").unwrap(),
            receiver: PartyId::new("vendor-a::1220cccc").unwrap(),
            amount: PositiveAmount::new(Amount::parse("10", d).unwrap()).unwrap(),
            instrument: cc.clone(),
            fees: SignedFees::new(vec![SignedFee {
                instrument: cc,
                amount: Amount::parse("0.25", d).unwrap(),
            }])
            .unwrap(),
            nonce: Nonce::new(3).unwrap(),
            expiry: ExpiryMicros::new(1_761_650_000_000_000).unwrap(),
            memo: Memo::new("Dataset licence | invoice 42").unwrap(),
        }
    }

    #[test]
    fn msg_01_builds_the_message_in_v3_field_order() {
        assert_eq!(
            canonical_message(&payment()),
            "c8/signed-batch/v3|org-1::1220aaaa|c8-validator::1220bbbb|reg-0001\
             |vendor-a::1220cccc|10.0|dso::1220dddd|Amulet|dso::1220dddd:Amulet:0.25|3\
             |1761650000000000|Dataset licence | invoice 42"
        );
    }

    #[test]
    fn msg_01_no_fees_and_an_empty_memo_leave_empty_fields() {
        let mut p = payment();
        p.fees = SignedFees::NONE;
        p.memo = Memo::new("").unwrap();
        let message = canonical_message(&p);
        assert!(message.contains("|Amulet||3|"), "{message}");
        assert!(message.ends_with("|1761650000000000|"), "{message}");
    }

    #[test]
    fn sig_01_signing_is_deterministic_and_low_s() {
        let message = canonical_message(&payment());
        let first = key().sign(message.as_bytes());
        let second = key().sign(message.as_bytes());
        assert_eq!(
            first, second,
            "RFC 6979: same key and message, same signature"
        );
        assert!(first.is_low_s());
        key()
            .public_key()
            .verify(message.as_bytes(), &first)
            .unwrap();
    }

    #[test]
    fn sig_02_a_high_s_signature_verifies() {
        let message = canonical_message(&payment());
        let low = key().sign(message.as_bytes()).inner();
        let (r, s) = low.split_scalars();
        let high = Signature::from_scalars(r, -s).unwrap();
        let high = AgentSignature::from_der_hex(&hex::encode(high.to_der().as_bytes())).unwrap();
        assert!(
            !high.is_low_s(),
            "test setup: this signature must be high-s"
        );
        key()
            .public_key()
            .verify(message.as_bytes(), &high)
            .unwrap();
    }

    #[test]
    fn sig_03_any_change_or_another_key_fails() {
        let p = payment();
        let message = canonical_message(&p);
        let signature = key().sign(message.as_bytes());
        let public = key().public_key();

        // A different amount rendering is a different message.
        let altered = message.replace("|10.0|", "|10|");
        assert_eq!(
            public.verify(altered.as_bytes(), &signature),
            Err(VerifyError)
        );

        let mut changed = p.clone();
        changed.nonce = Nonce::new(4).unwrap();
        assert_eq!(
            CantonV3::verify(&public, &changed, &signature),
            Err(VerifyError)
        );

        let mut changed = p.clone();
        changed.memo = Memo::new("Dataset licence | invoice 43").unwrap();
        assert_eq!(
            CantonV3::verify(&public, &changed, &signature),
            Err(VerifyError)
        );

        let other = AgentSigningKey::from_bytes(&[9u8; 32])
            .unwrap()
            .public_key();
        assert_eq!(
            other.verify(message.as_bytes(), &signature),
            Err(VerifyError)
        );
    }

    #[test]
    fn sig_04_malformed_keys_and_signatures_are_refused() {
        assert_eq!(
            AgentSignature::from_der_hex("zz"),
            Err(KeyError::BadHex("signature"))
        );
        assert_eq!(
            AgentSignature::from_der_hex("3006"),
            Err(KeyError::BadSignature)
        );
        assert_eq!(
            AgentSignature::from_der_hex(&"30".repeat(200)),
            Err(KeyError::BadHex("signature"))
        );
        assert_eq!(
            AgentPublicKey::from_der_hex("not hex"),
            Err(KeyError::BadHex("public key"))
        );
        assert_eq!(
            AgentPublicKey::from_der_hex("3000"),
            Err(KeyError::BadPublicKey)
        );
        assert!(AgentSigningKey::from_bytes(&[0u8; 32]).is_err());
        assert!(AgentSigningKey::from_bytes(&[1u8; 31]).is_err());
    }

    #[test]
    fn sig_05_public_key_der_round_trips() {
        let public = key().public_key();
        let der_hex = public.to_der_hex();
        assert_eq!(
            der_hex.len(),
            176,
            "uncompressed SubjectPublicKeyInfo is 88 bytes"
        );
        assert_eq!(AgentPublicKey::from_der_hex(&der_hex).unwrap(), public);
    }

    #[test]
    fn sch_01_the_scheme_trait_matches_the_functions() {
        let p = payment();
        assert_eq!(
            CantonV3::signing_input(&p),
            canonical_message(&p).into_bytes()
        );
        let signature = key().sign(&CantonV3::signing_input(&p));
        assert_eq!(
            CantonV3::verify(&key().public_key(), &p, &signature),
            Ok(())
        );
        assert_eq!(CantonV3::ID.as_str(), "canton_v3");
    }

    #[test]
    fn sec_01_the_signing_key_is_never_printed() {
        assert_eq!(format!("{:?}", key()), "AgentSigningKey(<redacted>)");
    }
}
