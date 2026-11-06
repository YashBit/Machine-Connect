//! What an agent can ask Liquid Gate (milestone 5): the use cases behind the agent's
//! HTTP API.
//!
//! `lg-api` turns HTTP into calls on [`AgentApi`] and the answers back into HTTP; it
//! decides nothing itself (P4). The engine implements [`AgentApi`] with admission
//! (milestone 8); until then the route tests use a fake.
//!
//! Values arrive as they were on the wire (text amounts, hex signatures). Checking
//! them, with `lg-core`'s parsers, is the engine's job.

use std::future::Future;

use lg_core::{PaymentId, PaymentStatus, Reason};
use thiserror::Error;

/// One fee leg a payment must sign: an instrument and an amount, as on the wire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeeLeg {
    /// The instrument's admin party.
    pub instrument_admin: String,
    /// The instrument's id.
    pub instrument_id: String,
    /// The fee, as a decimal string.
    pub amount: String,
}

/// A signed Canton payment's fields: the v3 canonical message, as the SDK sent them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CantonPayment {
    /// The organisation's party.
    pub sender: String,
    /// The provider party (C8's validator).
    pub provider: String,
    /// The delegation's registration id.
    pub registration_id: String,
    /// The receiver's party.
    pub receiver: String,
    /// The amount, as a decimal string.
    pub amount: String,
    /// The instrument's admin party.
    pub instrument_admin: String,
    /// The instrument's id.
    pub instrument_id: String,
    /// The signed fees, in signed order.
    pub fees: Vec<FeeLeg>,
    /// The delegation nonce.
    pub nonce: u64,
    /// The expiry, in microseconds since the epoch.
    pub expiry_micros: u64,
    /// The memo.
    pub memo: String,
}

/// A payment as `POST /v1/payments` delivers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmittedPayment {
    /// The SDK's payment id, which is also the idempotency key.
    pub payment_id: PaymentId,
    /// The rail the SDK signed for: `canton` in v0.1.
    pub rail: String,
    /// The signed fields.
    pub payment: CantonPayment,
    /// The agent's signature over the canonical message, hex.
    pub signature: String,
}

/// An agent's signed request that is not a payment, from its `lg-` headers. The engine
/// checks the signature against the delegation's key and spends the nonce once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRequest {
    /// Which delegation, and so which agent key, signed.
    pub registration_id: String,
    /// When the agent signed, in seconds since the epoch.
    pub timestamp: u64,
    /// A one-time value, so the request can't be replayed.
    pub nonce: String,
    /// The agent's signature, hex.
    pub signature: String,
    /// The HTTP method signed.
    pub method: String,
    /// The path signed.
    pub path: String,
}

/// What the engine says about one payment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaymentAnswer {
    /// Where the payment stands.
    pub status: PaymentStatus,
    /// Why, when it was refused or failed.
    pub reason: Option<Reason>,
    /// The nonce the agent's next payment must sign, when the engine knows it.
    pub next_nonce: Option<u64>,
    /// What was paid, when the payment is known.
    pub details: Option<PaymentDetails>,
}

/// What a known payment was for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaymentDetails {
    /// The receiver's address.
    pub receiver: String,
    /// The amount, as a decimal string.
    pub amount: String,
    /// The memo.
    pub memo: String,
}

/// Why the engine couldn't answer at all. (A refusal is an answer, not an error.)
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum EngineError {
    /// The request's signature is missing, wrong, too old, or its nonce was used.
    #[error("unauthenticated")]
    Unauthenticated,
    /// A dependency is down. Safe to retry under the same payment id.
    #[error("unavailable: {0}")]
    Unavailable(String),
    /// A bug.
    #[error("internal: {0}")]
    Internal(String),
}

/// The agent's use cases.
pub trait AgentApi: Send + Sync + 'static {
    /// The fee legs a payment on `rail` must sign now (`GET /v1/fees`).
    fn fee_quote(
        &self,
        rail: &str,
    ) -> impl Future<Output = Result<Vec<FeeLeg>, EngineError>> + Send;

    /// Admission of one signed payment (`POST /v1/payments`). The same payment id again
    /// gets the first answer back.
    fn submit_payment(
        &self,
        payment: SubmittedPayment,
    ) -> impl Future<Output = Result<PaymentAnswer, EngineError>> + Send;

    /// A payment's status, for the agent that made it (`GET /v1/payments/{id}`). An id
    /// the engine has never seen answers `refused` with `not_received`.
    fn payment_status(
        &self,
        caller: AgentRequest,
        payment_id: PaymentId,
    ) -> impl Future<Output = Result<PaymentAnswer, EngineError>> + Send;
}
