//! The organisation's JSON bodies, exactly as `spec/api.openapi.json` shows them. Unknown
//! fields are refused; fields with no value are left out, never sent as `null`.

use lg_engine::organisation_api::{RailAccountView, SigningContent, SigningRequestView};
use serde::{Deserialize, Serialize};

/// `POST /v1/rail-accounts` body.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RailAccountRequest {
    pub(crate) rail: String,
    pub(crate) public_key_hex: String,
}

/// `POST /v1/signing-requests/{id}` body: only the signature (D69).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SignatureRequest {
    pub(crate) signature_hex: String,
}

/// An account.
#[derive(Debug, Serialize)]
pub(crate) struct RailAccountBody {
    rail_account_id: String,
    rail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    party_id: Option<String>,
    status: &'static str,
    accepts_deposits: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    signing_request: Option<SigningRequestBody>,
}

impl From<RailAccountView> for RailAccountBody {
    fn from(account: RailAccountView) -> Self {
        RailAccountBody {
            rail_account_id: account.rail_account_id,
            rail: account.rail,
            party_id: account.party_id,
            status: account.status.as_str(),
            accepts_deposits: account.accepts_deposits,
            signing_request: account.signing_request.map(SigningRequestBody::from),
        }
    }
}

/// A signing request, with everything it asks to sign (D68).
#[derive(Debug, Serialize)]
pub(crate) struct SigningRequestBody {
    signing_request_id: String,
    purpose: &'static str,
    status: &'static str,
    rail_account_id: String,
    party_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent_id: Option<String>,
    summary: String,
    algorithm: &'static str,
    hash_hex: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    topology_transactions_b64: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prepared_transaction_b64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hashing_scheme_version: Option<String>,
    expires_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure: Option<String>,
}

impl From<SigningRequestView> for SigningRequestBody {
    fn from(request: SigningRequestView) -> Self {
        let (topology, prepared, scheme) = match request.content {
            SigningContent::Topology { transactions_b64 } => (Some(transactions_b64), None, None),
            SigningContent::PreparedTransaction {
                prepared_transaction_b64,
                hashing_scheme_version,
            } => (
                None,
                Some(prepared_transaction_b64),
                Some(hashing_scheme_version),
            ),
        };
        SigningRequestBody {
            signing_request_id: request.signing_request_id,
            purpose: request.purpose.as_str(),
            status: request.status.as_str(),
            rail_account_id: request.rail_account_id,
            party_id: request.party_id,
            agent_id: request.agent_id,
            summary: request.summary,
            algorithm: "ed25519",
            hash_hex: request.hash_hex,
            topology_transactions_b64: topology,
            prepared_transaction_b64: prepared,
            hashing_scheme_version: scheme,
            expires_at: request.expires_at,
            failure: request.failure,
        }
    }
}
