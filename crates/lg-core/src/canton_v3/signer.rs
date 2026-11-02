//! Agent-side signing. Compiled only for tests and with the `signer` feature.
//!
//! The backend never signs a payment (BUILD_README rule 5). Keeping the signer out of
//! the default build makes that a property of the binary, not a promise:
//! `tools/archcheck/rules.toml` fails CI if any crate enables `lg-core/signer` in a
//! normal dependency (scenario SEC-01). The SDK signs in Python; this exists for tests
//! and for cross-checking the SDK.

use std::fmt;

use k256::ecdsa::signature::Signer;
use k256::ecdsa::{Signature, SigningKey};

use super::keys::{AgentPublicKey, AgentSignature, KeyError};

/// An agent's private key. The secret is wiped from memory when this is dropped
/// (`k256`'s `SigningKey` zeroizes on drop) and is never printed.
pub struct AgentSigningKey(SigningKey);

impl AgentSigningKey {
    /// Loads a key from exactly 32 secret bytes. (`k256` alone would also accept a
    /// shorter slice and pad it; a truncated secret is a bug we refuse to hide.)
    pub fn from_bytes(secret: &[u8]) -> Result<Self, KeyError> {
        if secret.len() != 32 {
            return Err(KeyError::BadPrivateKey);
        }
        SigningKey::from_slice(secret)
            .map(AgentSigningKey)
            .map_err(|_| KeyError::BadPrivateKey)
    }

    /// The matching public key.
    pub fn public_key(&self) -> AgentPublicKey {
        AgentPublicKey::from_verifying_key(*self.0.verifying_key())
    }

    /// Signs `message`: SHA-256, deterministic nonce (RFC 6979), low-s.
    pub fn sign(&self, message: &[u8]) -> AgentSignature {
        let signature: Signature = self.0.sign(message);
        AgentSignature::from_signature(signature)
    }
}

impl fmt::Debug for AgentSigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AgentSigningKey(<redacted>)")
    }
}
