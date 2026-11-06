//! The agent's signed requests that are not payments: `lg/request/v1` (milestone 5).
//!
//! A payment authenticates itself with its v3 signature. Every other request an agent
//! makes (today, reading a payment's status) carries a signature over this message,
//! made with the same agent key:
//!
//! ```text
//! lg/request/v1|registration_id|timestamp|nonce|METHOD|path|body_sha256
//! ```
//!
//! - The prefix differs from a payment's (`c8/signed-batch/v3`), so a request's
//!   signature can never verify as a payment, nor a payment's as a request.
//! - `body_sha256` is the hex SHA-256 of the body (of nothing, for a `GET`), so the
//!   signature covers the body without carrying it.
//! - Freshness and one-time use are the engine's to check: the timestamp against the
//!   database's clock (rule 8), the nonce against `request_nonces`.
//!
//! Golden vectors, made by an independent implementation (Python's `cryptography`):
//! `tests/golden/lg_request_v1/` (scenario REQ-02).

use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::canton_v3::{AgentPublicKey, AgentSignature, RegistrationId};
use crate::scheme::VerifyError;

/// The first field of every request message.
pub const PREFIX: &str = "lg/request/v1";
/// The shortest nonce accepted: enough randomness that two never collide.
pub const MIN_NONCE_LEN: usize = 16;
/// The longest nonce accepted (the `request_nonces.nonce` column allows 128 bytes).
pub const MAX_NONCE_LEN: usize = 128;
/// The longest path accepted.
pub const MAX_PATH_LEN: usize = 1024;

/// A request field that can't be signed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RequestError {
    /// Not a valid registration id (the v3 rule: 1 to 255 visible characters, no `|`).
    #[error("registration id: {0}")]
    RegistrationId(String),
    /// Zero is not a time anyone signed at.
    #[error("the timestamp must be after the epoch")]
    Timestamp,
    /// Not 16 to 128 letters, digits, `-` or `_`.
    #[error("the nonce must be 16 to 128 letters, digits, `-` or `_`")]
    Nonce,
    /// Not 1 to 10 uppercase letters.
    #[error("the method must be 1 to 10 uppercase letters")]
    Method,
    /// Not `/` followed by visible ASCII without `|`, at most 1024 characters.
    #[error("the path must start with `/`: at most 1024 visible ASCII characters, no `|`")]
    Path,
}

/// The checked fields of one request, ready to sign or verify.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestFields {
    registration_id: RegistrationId,
    timestamp: u64,
    nonce: String,
    method: String,
    path: String,
    body_sha256: String,
}

impl RequestFields {
    /// Checks every field and hashes the body.
    pub fn new(
        registration_id: &str,
        timestamp: u64,
        nonce: &str,
        method: &str,
        path: &str,
        body: &[u8],
    ) -> Result<Self, RequestError> {
        let registration_id = RegistrationId::new(registration_id)
            .map_err(|error| RequestError::RegistrationId(error.to_string()))?;
        if timestamp == 0 {
            return Err(RequestError::Timestamp);
        }
        let nonce_ok = (MIN_NONCE_LEN..=MAX_NONCE_LEN).contains(&nonce.len())
            && nonce
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !nonce_ok {
            return Err(RequestError::Nonce);
        }
        let method_ok =
            (1..=10).contains(&method.len()) && method.bytes().all(|b| b.is_ascii_uppercase());
        if !method_ok {
            return Err(RequestError::Method);
        }
        let path_ok = path.starts_with('/')
            && path.len() <= MAX_PATH_LEN
            && path.bytes().all(|b| b.is_ascii_graphic() && b != b'|');
        if !path_ok {
            return Err(RequestError::Path);
        }
        Ok(RequestFields {
            registration_id,
            timestamp,
            nonce: nonce.to_owned(),
            method: method.to_owned(),
            path: path.to_owned(),
            body_sha256: hex::encode(Sha256::digest(body)),
        })
    }

    /// The delegation whose key must have signed.
    pub fn registration_id(&self) -> &RegistrationId {
        &self.registration_id
    }

    /// When the agent signed, in seconds since the epoch.
    pub fn timestamp(&self) -> u64 {
        self.timestamp
    }

    /// The one-time value.
    pub fn nonce(&self) -> &str {
        &self.nonce
    }
}

/// The exact text an agent signs for this request.
pub fn canonical_message(fields: &RequestFields) -> String {
    format!(
        "{PREFIX}|{}|{}|{}|{}|{}|{}",
        fields.registration_id,
        fields.timestamp,
        fields.nonce,
        fields.method,
        fields.path,
        fields.body_sha256
    )
}

/// Checks that `key` signed exactly this request. High-s signatures are accepted, as
/// for payments (decision D4).
pub fn verify(
    fields: &RequestFields,
    key: &AgentPublicKey,
    signature: &AgentSignature,
) -> Result<(), VerifyError> {
    key.verify(canonical_message(fields).as_bytes(), signature)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const NONCE: &str = "n0190b1a27c3d7e4f";
    const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

    #[test]
    fn req_01_the_message_has_seven_fields_in_order_and_unsignable_fields_are_refused() {
        let fields =
            RequestFields::new("reg-1", 1_900_000_000, NONCE, "GET", "/v1/payments/x", b"")
                .unwrap();
        assert_eq!(
            canonical_message(&fields),
            format!("lg/request/v1|reg-1|1900000000|{NONCE}|GET|/v1/payments/x|{EMPTY_SHA256}")
        );
        assert!(!canonical_message(&fields).starts_with(crate::canton_v3::PREFIX));
        assert_eq!((fields.timestamp(), fields.nonce()), (1_900_000_000, NONCE));
        assert_eq!(fields.registration_id().as_str(), "reg-1");

        let long_nonce = "a".repeat(MAX_NONCE_LEN + 1);
        let long_path = format!("/{}", "a".repeat(MAX_PATH_LEN));
        let cases: [(&str, u64, &str, &str, &str, RequestError); 9] = [
            (
                "",
                1,
                NONCE,
                "GET",
                "/a",
                RequestError::RegistrationId(String::new()),
            ),
            ("reg-1", 0, NONCE, "GET", "/a", RequestError::Timestamp),
            ("reg-1", 1, "short", "GET", "/a", RequestError::Nonce),
            ("reg-1", 1, &long_nonce, "GET", "/a", RequestError::Nonce),
            (
                "reg-1",
                1,
                "nonce|with|bars!!",
                "GET",
                "/a",
                RequestError::Nonce,
            ),
            ("reg-1", 1, NONCE, "get", "/a", RequestError::Method),
            ("reg-1", 1, NONCE, "GET", "a", RequestError::Path),
            ("reg-1", 1, NONCE, "GET", "/a b", RequestError::Path),
            ("reg-1", 1, NONCE, "GET", &long_path, RequestError::Path),
        ];
        for (registration_id, timestamp, nonce, method, path, expected) in cases {
            let refused = RequestFields::new(registration_id, timestamp, nonce, method, path, b"")
                .unwrap_err();
            let same_kind = std::mem::discriminant(&refused) == std::mem::discriminant(&expected);
            assert!(
                same_kind,
                "{refused:?} for {registration_id:?} {nonce:?} {method:?} {path:?}"
            );
        }
    }
}
