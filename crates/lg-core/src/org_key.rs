//! The organisation's key: Ed25519, the only key that controls its account (BUILD_README
//! §2 "Organisation key", ADR 0006).
//!
//! Liquid Gate never holds the private half (rule 5). It keeps the public half, sends it
//! to the ledger as Canton expects it (DER SubjectPublicKeyInfo), and checks that what the
//! organisation signs verifies over exactly the hash it was asked to sign, before
//! anything is sent (D69). Verification is strict: no small-order keys, no malleable
//! signatures.

use ed25519_dalek::{Signature, VerifyingKey};
use thiserror::Error;

/// Bytes before the 32 key bytes in an Ed25519 SubjectPublicKeyInfo (RFC 8410):
/// `SEQUENCE { SEQUENCE { OID 1.3.101.112 }, BIT STRING { 0x00, key } }`.
const SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

/// Why a key or a signature can't be used.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum OrgKeyError {
    /// Not 32 bytes of hex, or not a point on the curve.
    #[error("the organisation's key must be 32 bytes of Ed25519, hex")]
    BadKey,
    /// Not 64 bytes of hex.
    #[error("a signature must be 64 bytes of Ed25519, hex")]
    BadSignature,
    /// The signature doesn't verify over this hash with this key.
    #[error("the signature doesn't verify against this hash and key")]
    DoesNotVerify,
}

/// An organisation's Ed25519 public key.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct OrganisationKey(VerifyingKey);

impl std::fmt::Debug for OrganisationKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "OrganisationKey({})", hex::encode(self.0.as_bytes()))
    }
}

impl OrganisationKey {
    /// The key from its 32 bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, OrgKeyError> {
        let bytes: [u8; 32] = bytes.try_into().map_err(|_| OrgKeyError::BadKey)?;
        VerifyingKey::from_bytes(&bytes)
            .map(OrganisationKey)
            .map_err(|_| OrgKeyError::BadKey)
    }

    /// The key from 64 hex characters.
    pub fn from_hex(text: &str) -> Result<Self, OrgKeyError> {
        if text.len() != 64 {
            return Err(OrgKeyError::BadKey);
        }
        let bytes = hex::decode(text).map_err(|_| OrgKeyError::BadKey)?;
        Self::from_bytes(&bytes)
    }

    /// The 32 key bytes.
    pub fn as_bytes(&self) -> &[u8; 32] {
        self.0.as_bytes()
    }

    /// The key as a DER SubjectPublicKeyInfo: 44 bytes, the form Canton's
    /// `CRYPTO_KEY_FORMAT_DER_X509_SUBJECT_PUBLIC_KEY_INFO` expects.
    pub fn to_spki_der(&self) -> Vec<u8> {
        let mut der = Vec::with_capacity(SPKI_PREFIX.len() + 32);
        der.extend_from_slice(&SPKI_PREFIX);
        der.extend_from_slice(self.0.as_bytes());
        der
    }

    /// Checks `signature` over exactly `hash`. `Ok` only if this key signed these bytes.
    pub fn verify(&self, hash: &[u8], signature: &[u8; 64]) -> Result<(), OrgKeyError> {
        let signature = Signature::from_bytes(signature);
        self.0
            .verify_strict(hash, &signature)
            .map_err(|_| OrgKeyError::DoesNotVerify)
    }
}

/// Reads a signature from 128 hex characters.
pub fn signature_from_hex(text: &str) -> Result<[u8; 64], OrgKeyError> {
    if text.len() != 128 {
        return Err(OrgKeyError::BadSignature);
    }
    let bytes = hex::decode(text).map_err(|_| OrgKeyError::BadSignature)?;
    bytes.try_into().map_err(|_| OrgKeyError::BadSignature)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn signing_key() -> SigningKey {
        SigningKey::from_bytes(&[7u8; 32])
    }

    #[test]
    fn oky_01_a_key_is_32_bytes_of_ed25519_and_its_der_form_is_canton_spki() {
        let key = signing_key().verifying_key();
        let ours = OrganisationKey::from_hex(&hex::encode(key.as_bytes())).unwrap();
        assert_eq!(ours.as_bytes(), key.as_bytes());

        let der = ours.to_spki_der();
        assert_eq!(der.len(), 44);
        assert_eq!(hex::encode(&der[..12]), "302a300506032b6570032100");
        assert_eq!(&der[12..], key.as_bytes());

        for bad in ["", "00", &"zz".repeat(32), &"ab".repeat(33)] {
            assert_eq!(
                OrganisationKey::from_hex(bad),
                Err(OrgKeyError::BadKey),
                "{bad}"
            );
        }
    }

    #[test]
    fn oky_01_a_signature_verifies_only_over_the_exact_hash_with_this_key() {
        let signer = signing_key();
        let key = OrganisationKey::from_bytes(signer.verifying_key().as_bytes()).unwrap();
        let hash = [0x12, 0x20, 1, 2, 3, 4];
        let signature = signer.sign(&hash).to_bytes();
        assert_eq!(key.verify(&hash, &signature), Ok(()));

        // Another hash, another key, a flipped bit: all refused.
        assert_eq!(
            key.verify(&[0x12, 0x20, 1, 2, 3, 5], &signature),
            Err(OrgKeyError::DoesNotVerify)
        );
        let other = SigningKey::from_bytes(&[8u8; 32]);
        let other_key = OrganisationKey::from_bytes(other.verifying_key().as_bytes()).unwrap();
        assert_eq!(
            other_key.verify(&hash, &signature),
            Err(OrgKeyError::DoesNotVerify)
        );
        let mut flipped = signature;
        flipped[0] ^= 1;
        assert_eq!(key.verify(&hash, &flipped), Err(OrgKeyError::DoesNotVerify));

        let hex_signature = hex::encode(signature);
        assert_eq!(signature_from_hex(&hex_signature), Ok(signature));
        assert_eq!(
            signature_from_hex(&hex_signature[2..]),
            Err(OrgKeyError::BadSignature)
        );
        assert_eq!(
            signature_from_hex(&"zz".repeat(64)),
            Err(OrgKeyError::BadSignature)
        );
    }
}
