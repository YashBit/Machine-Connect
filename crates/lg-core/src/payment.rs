//! What an agent is told about a payment (milestone 5): its id, its status and, when
//! it did not go through, why.
//!
//! The one home for the reason codes, their messages and the statuses is `spec/`
//! (`reasons.json`, `agent-tools.json`). These types mirror it so Rust code can't
//! misspell a code, and test API-05 keeps the two in step both ways.

use std::fmt;

use thiserror::Error;

/// A payment's id: `pay_` and a lowercase, hyphenated UUID. The SDK makes it before it
/// calls Liquid Gate, and it doubles as the payment's idempotency key, so `pay` always
/// has an id to give the model, even when Liquid Gate can't be reached.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PaymentId(String);

/// The text isn't `pay_` and a lowercase, hyphenated UUID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("a payment id is `pay_` and a lowercase, hyphenated UUID")]
pub struct PaymentIdError;

impl PaymentId {
    /// Parses `pay_xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx` (lowercase hex digits).
    pub fn parse(text: &str) -> Result<Self, PaymentIdError> {
        let uuid = text.strip_prefix("pay_").ok_or(PaymentIdError)?;
        let well_formed = uuid.len() == 36
            && uuid.bytes().enumerate().all(|(index, byte)| match index {
                8 | 13 | 18 | 23 => byte == b'-',
                _ => byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte),
            });
        if well_formed {
            Ok(PaymentId(text.to_owned()))
        } else {
            Err(PaymentIdError)
        }
    }

    /// The id as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PaymentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Where a payment stands, as the model reads it (`spec/agent-tools.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PaymentStatus {
    /// Accepted and on its way.
    Pending,
    /// Paid: the money has moved.
    Settled,
    /// Not accepted. No money moved.
    Refused,
    /// Accepted, but it could not be completed. No money moved.
    Failed,
    /// Liquid Gate could not be reached. The SDK says this; the backend never does.
    Unconfirmed,
}

impl PaymentStatus {
    /// Every status.
    pub const ALL: [PaymentStatus; 5] = [
        PaymentStatus::Pending,
        PaymentStatus::Settled,
        PaymentStatus::Refused,
        PaymentStatus::Failed,
        PaymentStatus::Unconfirmed,
    ];

    /// The status as on the wire.
    pub const fn as_str(self) -> &'static str {
        match self {
            PaymentStatus::Pending => "pending",
            PaymentStatus::Settled => "settled",
            PaymentStatus::Refused => "refused",
            PaymentStatus::Failed => "failed",
            PaymentStatus::Unconfirmed => "unconfirmed",
        }
    }
}

/// Why a payment was refused or failed (`spec/reasons.json`, which also holds the
/// message the model reads for each).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reason {
    /// `receiver_not_allowed`
    ReceiverNotAllowed,
    /// `rail_not_funded`
    RailNotFunded,
    /// `agent_not_active`
    AgentNotActive,
    /// `agent_revoked`
    AgentRevoked,
    /// `no_budget`
    NoBudget,
    /// `over_payment_limit`
    OverPaymentLimit,
    /// `over_daily_limit`
    OverDailyLimit,
    /// `over_max_fee`
    OverMaxFee,
    /// `possible_duplicate`
    PossibleDuplicate,
    /// `too_many_pending`
    TooManyPending,
    /// `insufficient_funds`
    InsufficientFunds,
    /// `fee_changed`
    FeeChanged,
    /// `wrong_nonce`
    WrongNonce,
    /// `expired`
    Expired,
    /// `expiry_too_long`
    ExpiryTooLong,
    /// `earlier_payment_failed`
    EarlierPaymentFailed,
    /// `rejected_by_ledger`
    RejectedByLedger,
    /// `too_many_attempts`
    TooManyAttempts,
    /// `not_received`
    NotReceived,
    /// `invalid_request`
    InvalidRequest,
}

impl Reason {
    /// Every reason.
    pub const ALL: [Reason; 20] = [
        Reason::ReceiverNotAllowed,
        Reason::RailNotFunded,
        Reason::AgentNotActive,
        Reason::AgentRevoked,
        Reason::NoBudget,
        Reason::OverPaymentLimit,
        Reason::OverDailyLimit,
        Reason::OverMaxFee,
        Reason::PossibleDuplicate,
        Reason::TooManyPending,
        Reason::InsufficientFunds,
        Reason::FeeChanged,
        Reason::WrongNonce,
        Reason::Expired,
        Reason::ExpiryTooLong,
        Reason::EarlierPaymentFailed,
        Reason::RejectedByLedger,
        Reason::TooManyAttempts,
        Reason::NotReceived,
        Reason::InvalidRequest,
    ];

    /// The code, as on the wire and in the database.
    pub const fn code(self) -> &'static str {
        match self {
            Reason::ReceiverNotAllowed => "receiver_not_allowed",
            Reason::RailNotFunded => "rail_not_funded",
            Reason::AgentNotActive => "agent_not_active",
            Reason::AgentRevoked => "agent_revoked",
            Reason::NoBudget => "no_budget",
            Reason::OverPaymentLimit => "over_payment_limit",
            Reason::OverDailyLimit => "over_daily_limit",
            Reason::OverMaxFee => "over_max_fee",
            Reason::PossibleDuplicate => "possible_duplicate",
            Reason::TooManyPending => "too_many_pending",
            Reason::InsufficientFunds => "insufficient_funds",
            Reason::FeeChanged => "fee_changed",
            Reason::WrongNonce => "wrong_nonce",
            Reason::Expired => "expired",
            Reason::ExpiryTooLong => "expiry_too_long",
            Reason::EarlierPaymentFailed => "earlier_payment_failed",
            Reason::RejectedByLedger => "rejected_by_ledger",
            Reason::TooManyAttempts => "too_many_attempts",
            Reason::NotReceived => "not_received",
            Reason::InvalidRequest => "invalid_request",
        }
    }

    /// The reason with this code, if there is one.
    pub fn from_code(code: &str) -> Option<Reason> {
        Reason::ALL.into_iter().find(|reason| reason.code() == code)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const REASONS: &str = include_str!("../../../spec/reasons.json");
    const TOOLS: &str = include_str!("../../../spec/agent-tools.json");

    #[test]
    fn api_05_reasons_and_statuses_mirror_the_spec_both_ways() {
        let reasons: serde_json::Value = serde_json::from_str(REASONS).unwrap();
        let mut spec_codes: Vec<&str> = reasons["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .map(|reason| reason["code"].as_str().unwrap())
            .collect();
        let mut our_codes: Vec<&str> = Reason::ALL.iter().map(|reason| reason.code()).collect();
        spec_codes.sort_unstable();
        our_codes.sort_unstable();
        assert_eq!(our_codes, spec_codes);
        for reason in Reason::ALL {
            assert_eq!(Reason::from_code(reason.code()), Some(reason));
        }
        assert_eq!(Reason::from_code("not_a_reason"), None);

        let tools: serde_json::Value = serde_json::from_str(TOOLS).unwrap();
        let mut spec_statuses: Vec<&str> = tools["statuses"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        let mut our_statuses: Vec<&str> = PaymentStatus::ALL
            .iter()
            .map(|status| status.as_str())
            .collect();
        spec_statuses.sort_unstable();
        our_statuses.sort_unstable();
        assert_eq!(our_statuses, spec_statuses);
    }

    #[test]
    fn api_06_a_payment_id_is_pay_and_a_lowercase_hyphenated_uuid() {
        let good = "pay_0190b1a2-7c3d-7e4f-8a5b-6c7d8e9f0a1b";
        assert_eq!(PaymentId::parse(good).unwrap().as_str(), good);
        assert_eq!(PaymentId::parse(good).unwrap().to_string(), good);
        for bad in [
            "",
            "pay_",
            "0190b1a2-7c3d-7e4f-8a5b-6c7d8e9f0a1b",
            "PAY_0190b1a2-7c3d-7e4f-8a5b-6c7d8e9f0a1b",
            "pay_0190B1A2-7c3d-7e4f-8a5b-6c7d8e9f0a1b",
            "pay_0190b1a2-7c3d-7e4f-8a5b-6c7d8e9f0a1",
            "pay_0190b1a2-7c3d-7e4f-8a5b-6c7d8e9f0a1b0",
            "pay_0190b1a2_7c3d-7e4f-8a5b-6c7d8e9f0a1b",
            "pay_0190b1a27-c3d-7e4f-8a5b-6c7d8e9f0a1b",
        ] {
            assert_eq!(PaymentId::parse(bad), Err(PaymentIdError), "{bad:?}");
        }
    }
}
