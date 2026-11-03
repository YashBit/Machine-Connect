//! `TestAgentKey`: an agent's signing key, for tests only.
//!
//! It signs the way the SDK will (BUILD_README §3.3): ECDSA over secp256k1, hashing
//! with SHA-256, deterministic (RFC 6979), low-s (`k256` normalises), DER-encoded.
//!
//! It calls `k256` directly instead of `lg-core`'s signer: agent signing must stay out
//! of every normal dependency (decision D15, checked by `tools/archcheck`), and the
//! testkit's library code needs to sign. A side benefit: the rail under test always
//! checks signatures and keys that `lg-core` didn't write.

use std::fmt;

use k256::ecdsa::signature::Signer;
use k256::ecdsa::{Signature, SigningKey};
use k256::elliptic_curve::sec1::ToEncodedPoint;
use lg_core::canton_v3::{AgentPublicKey, AgentSignature};

/// The DER header of a SubjectPublicKeyInfo holding an uncompressed secp256k1 point
/// (RFC 5480). With the 65-byte point it makes the 88 bytes that `lg-core` and
/// Python's `cryptography` write (scenario SIG-05). Written out by hand, so it needs no
/// `k256` encoding feature.
const SPKI_PREFIX: [u8; 23] = [
    0x30, 0x56, // SEQUENCE, 86 bytes
    0x30, 0x10, // SEQUENCE, 16 bytes: the algorithm
    0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, // OID id-ecPublicKey
    0x06, 0x05, 0x2b, 0x81, 0x04, 0x00, 0x0a, // OID secp256k1
    0x03, 0x42, 0x00, // BIT STRING, 66 bytes, no unused bits
];

/// An agent's secp256k1 signing key, for tests only. See the module docs.
pub struct TestAgentKey(SigningKey);

impl TestAgentKey {
    /// The key whose secret is `n` as a 32-byte big-endian number. The same `n` always
    /// gives the same key, so a failing test replays exactly. `n` must not be zero.
    pub fn from_index(n: u64) -> Self {
        assert_ne!(n, 0, "a secret of zero is not a key");
        let mut secret = [0u8; 32];
        secret[24..].copy_from_slice(&n.to_be_bytes());
        TestAgentKey(SigningKey::from_slice(&secret).expect("1 ≤ n < 2^64 is a valid secret"))
    }

    /// The public key, read by `lg-core` exactly as it reads one from a registration
    /// (hex of a DER SubjectPublicKeyInfo).
    pub fn public_key(&self) -> AgentPublicKey {
        let point = self.0.verifying_key().as_affine().to_encoded_point(false);
        let der = [SPKI_PREFIX.as_slice(), point.as_bytes()].concat();
        AgentPublicKey::from_der_hex(&hex::encode(der))
            .expect("lg-core reads a DER SubjectPublicKeyInfo")
    }

    /// Signs `message`, the UTF-8 bytes of the canonical message.
    pub fn sign(&self, message: &[u8]) -> AgentSignature {
        let signature: Signature = self.0.sign(message);
        AgentSignature::from_der_hex(&hex::encode(signature.to_der().as_bytes()))
            .expect("lg-core reads a DER signature")
    }
}

/// Never prints the secret, like `lg-core`'s own key (scenario SEC-01).
impl fmt::Debug for TestAgentKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TestAgentKey(<redacted>)")
    }
}
