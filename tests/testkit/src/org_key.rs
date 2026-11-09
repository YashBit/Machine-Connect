//! [`TestOrgKey`]: an organisation's Ed25519 key for tests. In real use the organisation
//! keeps it, and Liquid Gate never sees it (rule 5).

use ed25519_dalek::{Signer, SigningKey};

/// An organisation's signing key, from a fixed seed.
#[derive(Debug)]
pub struct TestOrgKey(SigningKey);

impl TestOrgKey {
    /// The key whose seed is 32 copies of `seed`.
    pub fn new(seed: u8) -> Self {
        TestOrgKey(SigningKey::from_bytes(&[seed; 32]))
    }

    /// The public key, as `POST /v1/rail-accounts` takes it: 64 hex characters.
    pub fn public_hex(&self) -> String {
        hex::encode(self.0.verifying_key().as_bytes())
    }

    /// The signature over `message`, as `POST /v1/signing-requests/{id}` takes it.
    pub fn sign_hex(&self, message: &[u8]) -> String {
        hex::encode(self.0.sign(message).to_bytes())
    }
}
