//! Agent public keys and signatures for the Canton v3 scheme.
//!
//! Both travel as hex of their DER encodings: keys as SubjectPublicKeyInfo, signatures
//! as an ECDSA `SEQUENCE { r, s }` (BUILD_README §3.3). They are parsed once, at the
//! edge, into typed values; nothing inside the crate handles raw hex.
//!
//! Verification accepts low-s and high-s signatures alike (decision D4): other signers,
//! such as wallet-backend's randomised reference and Python's `cryptography`, produce
//! high-s about half the time, and the Daml side accepts them.

use k256::ecdsa::signature::Verifier;
use k256::ecdsa::{Signature, VerifyingKey};
use k256::pkcs8::{DecodePublicKey, EncodePublicKey};
use thiserror::Error;

use crate::scheme::VerifyError;

/// The longest public key we read, in hex characters (an uncompressed SPKI is 176).
const MAX_KEY_HEX: usize = 256;
/// The longest signature we read, in hex characters (a DER signature is at most 144).
const MAX_SIGNATURE_HEX: usize = 160;

/// Why a key or signature could not be read.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum KeyError {
    /// The text is not valid hex, or is too long to be what it claims.
    #[error("{0} is not valid hex of the expected length")]
    BadHex(&'static str),
    /// The bytes are not a DER SubjectPublicKeyInfo for a secp256k1 point.
    #[error("public key is not a DER-encoded secp256k1 key")]
    BadPublicKey,
    /// The bytes are not a DER-encoded ECDSA signature.
    #[error("signature is not a DER-encoded ECDSA signature")]
    BadSignature,
    /// The bytes are not a valid secp256k1 private key.
    #[error("private key is not a valid secp256k1 key")]
    BadPrivateKey,
}

fn decode_hex(text: &str, what: &'static str, max: usize) -> Result<Vec<u8>, KeyError> {
    if text.len() > max {
        return Err(KeyError::BadHex(what));
    }
    hex::decode(text).map_err(|_| KeyError::BadHex(what))
}

/// An agent's public key, as registered in its delegation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentPublicKey(VerifyingKey);

impl AgentPublicKey {
    /// Reads hex of a DER SubjectPublicKeyInfo (compressed or uncompressed point).
    pub fn from_der_hex(text: &str) -> Result<Self, KeyError> {
        let der = decode_hex(text, "public key", MAX_KEY_HEX)?;
        VerifyingKey::from_public_key_der(&der)
            .map(AgentPublicKey)
            .map_err(|_| KeyError::BadPublicKey)
    }

    /// Lower-case hex of the DER SubjectPublicKeyInfo, uncompressed point: the same
    /// bytes Python's `cryptography` produces (scenario SIG-05).
    pub fn to_der_hex(&self) -> String {
        // Encoding a valid key cannot fail; an empty string would fail every later check.
        k256::PublicKey::from(&self.0)
            .to_public_key_der()
            .map(|doc| hex::encode(doc.as_bytes()))
            .unwrap_or_default()
    }

    /// Checks a signature over `message` (SHA-256 inside). Accepts high-s: `k256` verifies
    /// only low-s, so a high-s signature is turned into its low-s twin first (D4).
    pub fn verify(&self, message: &[u8], signature: &AgentSignature) -> Result<(), VerifyError> {
        self.0
            .verify(message, &signature.0.normalize_s())
            .map_err(|_| VerifyError)
    }

    #[cfg(any(test, feature = "signer"))]
    pub(crate) fn from_verifying_key(key: VerifyingKey) -> Self {
        AgentPublicKey(key)
    }
}

/// An agent's ECDSA signature over a payment message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentSignature(Signature);

impl AgentSignature {
    /// Reads hex of a DER signature.
    pub fn from_der_hex(text: &str) -> Result<Self, KeyError> {
        let der = decode_hex(text, "signature", MAX_SIGNATURE_HEX)?;
        Signature::from_der(&der)
            .map(AgentSignature)
            .map_err(|_| KeyError::BadSignature)
    }

    /// Lower-case hex of the DER encoding.
    pub fn to_der_hex(&self) -> String {
        hex::encode(self.0.to_der().as_bytes())
    }

    /// True if `s` is in the lower half of the curve order (what our signer produces):
    /// normalising it changes nothing.
    pub fn is_low_s(&self) -> bool {
        self.0.normalize_s() == self.0
    }

    #[cfg(any(test, feature = "signer"))]
    pub(crate) fn from_signature(signature: Signature) -> Self {
        AgentSignature(signature)
    }

    #[cfg(test)]
    pub(crate) fn inner(&self) -> Signature {
        self.0
    }
}
