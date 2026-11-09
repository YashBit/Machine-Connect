//! What the organisation can ask Liquid Gate (milestone 6; ADR 0006, ADR 0007): the use
//! cases behind the organisation's HTTP routes.
//!
//! `lg-api` reads the bearer token, asks [`OrganisationApi::authenticate`] who is
//! calling, and passes the [`Caller`] to each use case; it decides nothing itself (P4).
//! Each use case checks the caller's role (D67): reading is open to members, opening an
//! account and signing are an owner's. Ids travel as text, as on the wire.

use std::future::Future;

pub use lg_store::rail_accounts::AccountStatus;
pub use lg_store::signing_requests::{Purpose, RequestStatus};
use thiserror::Error;

/// What a caller may do (D67).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Everything. An API key acts as an owner.
    Owner,
    /// Reads, and stops things.
    Member,
}

/// Who is calling, as [`OrganisationApi::authenticate`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    /// The organisation, as text.
    pub organisation_id: String,
    /// As what.
    pub role: Role,
}

/// `POST /v1/rail-accounts`, as sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenAccount {
    /// `canton` in v0.1.
    pub rail: String,
    /// The organisation's Ed25519 public key, 64 hex characters.
    pub public_key_hex: String,
}

/// An account, as the organisation sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RailAccountView {
    /// The account.
    pub rail_account_id: String,
    /// `canton`.
    pub rail: String,
    /// The party id, once the ledger has proposed one.
    pub party_id: Option<String>,
    /// Where it stands.
    pub status: AccountStatus,
    /// Whether deposits arrive without a signature each (milestone 7).
    pub accepts_deposits: bool,
    /// The request waiting for the organisation's signature, if any.
    pub signing_request: Option<SigningRequestView>,
}

/// What the organisation is asked to sign: everything the hash covers (D68).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SigningContent {
    /// Opening an account: the party's topology transactions, base64.
    Topology {
        /// As the ledger gave them.
        transactions_b64: Vec<String>,
    },
    /// Everything else: a prepared transaction (milestone 7).
    PreparedTransaction {
        /// As the ledger gave it, base64.
        prepared_transaction_b64: String,
        /// How the ledger hashed it.
        hashing_scheme_version: String,
    },
}

/// A signing request, as the organisation sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SigningRequestView {
    /// The request.
    pub signing_request_id: String,
    /// What signing does.
    pub purpose: Purpose,
    /// Where it stands.
    pub status: RequestStatus,
    /// The account it acts for.
    pub rail_account_id: String,
    /// The party it acts as.
    pub party_id: String,
    /// The agent, for an agent's grant or revocation.
    pub agent_id: Option<String>,
    /// What signing does, in a sentence.
    pub summary: String,
    /// What to sign, hex.
    pub hash_hex: String,
    /// Everything the hash covers.
    pub content: SigningContent,
    /// When it expires, RFC 3339 in UTC.
    pub expires_at: String,
    /// When failed: what the ledger said.
    pub failure: Option<String>,
}

/// Why the engine couldn't do what was asked. Each maps to one HTTP status in `lg-api`.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum OrgError {
    /// No valid API key (or, later, person token).
    #[error("unauthenticated")]
    Unauthenticated,
    /// The caller's role doesn't allow it.
    #[error("forbidden")]
    Forbidden,
    /// No such thing in this organisation.
    #[error("not found")]
    NotFound,
    /// It can't be done in the state things are in. Says why.
    #[error("conflict: {0}")]
    Conflict(String),
    /// The request is malformed. Says what.
    #[error("invalid: {0}")]
    Invalid(String),
    /// A dependency is down; nothing was done that can't be repeated. Retry.
    #[error("unavailable: {0}")]
    Unavailable(String),
    /// A bug.
    #[error("internal: {0}")]
    Internal(String),
}

/// The organisation's use cases.
pub trait OrganisationApi: Send + Sync + 'static {
    /// Who sends `bearer`. In v0.1 only API keys are accepted (D78).
    fn authenticate(&self, bearer: &str) -> impl Future<Output = Result<Caller, OrgError>> + Send;

    /// Opens the organisation's account on a rail, answering with the signing request
    /// for it (`POST /v1/rail-accounts`). Owners only.
    fn open_account(
        &self,
        caller: &Caller,
        request: OpenAccount,
    ) -> impl Future<Output = Result<RailAccountView, OrgError>> + Send;

    /// One account (`GET /v1/rail-accounts/{id}`). Finishes an opening whose outcome was
    /// still unknown, if it can (D76).
    fn rail_account(
        &self,
        caller: &Caller,
        rail_account_id: &str,
    ) -> impl Future<Output = Result<RailAccountView, OrgError>> + Send;

    /// One signing request (`GET /v1/signing-requests/{id}`), finishing it in the same way.
    fn signing_request(
        &self,
        caller: &Caller,
        signing_request_id: &str,
    ) -> impl Future<Output = Result<SigningRequestView, OrgError>> + Send;

    /// The organisation's signature for a request (`POST /v1/signing-requests/{id}`):
    /// checked, written ahead, then carried out on the ledger. Owners only.
    fn sign(
        &self,
        caller: &Caller,
        signing_request_id: &str,
        signature_hex: &str,
    ) -> impl Future<Output = Result<SigningRequestView, OrgError>> + Send;
}
