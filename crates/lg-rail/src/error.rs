//! The two ways a ledger call can fail (BUILD_README §5 rule 3, §3.1).
//!
//! Every failed call to a ledger answers one question: **did anything happen?**
//!
//! - [`LedgerError::DefinitelyRejected`]: no. The ledger refused the request, so no
//!   money moved. The caller may release holds, requeue intents, or try again later.
//! - [`LedgerError::OutcomeUnknown`]: we can't tell. The request may have executed.
//!   The caller must keep every hold and reservation and let reconciliation decide.
//!
//! There is no third answer. Each rail (`lg-canton`, later `lg-arc`) maps its own
//! errors onto these two, and code above `lg-rail` only ever sees these two. Getting
//! the mapping wrong in one direction releases money that may have moved; in the
//! other, it leaves payments stuck. That is why the mapping is tested per rail.
//!
//! The `kind` inside each class tells the caller *what to do next* (refresh a stale
//! contract, alert on bad credentials, back off), never *whether money moved*.
//!
//! The kinds follow wallet-backend's `common/services/ledger/error.py` and the drain's
//! `definitive_rejection`, with two deliberate changes: a refusal because the ledger
//! was busy is a rejection (nothing was committed) that is still worth retrying, and
//! "this command was already submitted" is an unknown outcome, never a rejection.

use std::fmt;

use thiserror::Error;

/// The longest `detail` kept, in bytes. Ledger error bodies can be large; this keeps
/// logs and database rows bounded.
pub const MAX_DETAIL_LEN: usize = 2048;

/// A failed ledger call, sorted into one of exactly two outcomes.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LedgerError {
    /// The ledger certainly did nothing. Safe to release holds and requeue.
    #[error("definitely rejected ({kind}): {detail}")]
    DefinitelyRejected {
        /// Why, as a category the caller can act on.
        kind: RejectionKind,
        /// What the ledger said, truncated to [`MAX_DETAIL_LEN`] bytes.
        detail: String,
    },
    /// The ledger may or may not have acted. Hold everything; reconcile.
    #[error("outcome unknown ({kind}): {detail}")]
    OutcomeUnknown {
        /// Why we can't tell, as a category.
        kind: UnknownKind,
        /// What we observed, truncated to [`MAX_DETAIL_LEN`] bytes.
        detail: String,
    },
}

/// Why a request was definitely rejected. Decides the next step, not the money.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RejectionKind {
    /// The request itself is malformed (HTTP 400). A bug on our side: alert.
    InvalidRequest,
    /// Our credentials or rights are refused (401, 403). Configuration: alert.
    Unauthorized,
    /// A contract or resource doesn't exist (404).
    NotFound,
    /// The request conflicts with ledger state (409).
    Conflict,
    /// An input contract is no longer active (a spent holding, a recreated
    /// delegation). Refresh the contract ids and try again (BUILD_README A3.5).
    StaleContract,
    /// A ledger rule refused it (a Daml assertion such as "Nonce mismatch").
    LedgerRule,
    /// The ledger was too busy and committed nothing: sequencer backpressure or
    /// overload, not sequenced in time, mediator timeout, no synchronizer. Safe to
    /// retry later, even for a write (wallet-backend retries these too).
    Busy,
    /// Anything else the rail is certain was refused.
    Other,
}

/// Why the outcome is unknown. Decides whether a retry is worthwhile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnknownKind {
    /// No answer in time (read or connect timeout).
    Timeout,
    /// The connection broke before an answer arrived.
    ConnectionLost,
    /// The server failed while handling the request (HTTP 500).
    ServerError,
    /// The service said it is unavailable (gRPC `UNAVAILABLE` in the error body).
    Unavailable,
    /// The ledger says this exact command was already submitted. It may well have
    /// executed the first time, so this is *not* a rejection: releasing money here
    /// could release a payment that moved. Reconciliation decides.
    Duplicate,
    /// Anything else where we can't tell.
    Other,
}

impl LedgerError {
    /// A definite rejection, with `detail` truncated to [`MAX_DETAIL_LEN`] bytes.
    pub fn rejected(kind: RejectionKind, detail: impl Into<String>) -> Self {
        LedgerError::DefinitelyRejected {
            kind,
            detail: bounded(detail.into()),
        }
    }

    /// An unknown outcome, with `detail` truncated to [`MAX_DETAIL_LEN`] bytes.
    pub fn unknown(kind: UnknownKind, detail: impl Into<String>) -> Self {
        LedgerError::OutcomeUnknown {
            kind,
            detail: bounded(detail.into()),
        }
    }

    /// True when the ledger certainly did nothing, so holds and reservations may be
    /// released. False means: keep them, and let reconciliation decide.
    pub fn nothing_happened(&self) -> bool {
        matches!(self, LedgerError::DefinitelyRejected { .. })
    }

    /// The rejection's kind when the ledger certainly did nothing; `None` otherwise.
    pub fn rejection_kind(&self) -> Option<RejectionKind> {
        match self {
            LedgerError::DefinitelyRejected { kind, .. } => Some(*kind),
            LedgerError::OutcomeUnknown { .. } => None,
        }
    }

    /// Why the outcome is unknown; `None` when the ledger certainly did nothing.
    pub fn unknown_kind(&self) -> Option<UnknownKind> {
        match self {
            LedgerError::OutcomeUnknown { kind, .. } => Some(*kind),
            LedgerError::DefinitelyRejected { .. } => None,
        }
    }

    /// The detail text.
    pub fn detail(&self) -> &str {
        match self {
            LedgerError::DefinitelyRejected { detail, .. }
            | LedgerError::OutcomeUnknown { detail, .. } => detail,
        }
    }
}

/// Cuts `text` to at most [`MAX_DETAIL_LEN`] bytes, on a character boundary.
fn bounded(mut text: String) -> String {
    if text.len() > MAX_DETAIL_LEN {
        let mut end = MAX_DETAIL_LEN;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

impl fmt::Display for RejectionKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            RejectionKind::InvalidRequest => "invalid_request",
            RejectionKind::Unauthorized => "unauthorized",
            RejectionKind::NotFound => "not_found",
            RejectionKind::Conflict => "conflict",
            RejectionKind::StaleContract => "stale_contract",
            RejectionKind::LedgerRule => "ledger_rule",
            RejectionKind::Busy => "busy",
            RejectionKind::Other => "other",
        })
    }
}

impl fmt::Display for UnknownKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            UnknownKind::Timeout => "timeout",
            UnknownKind::ConnectionLost => "connection_lost",
            UnknownKind::ServerError => "server_error",
            UnknownKind::Unavailable => "unavailable",
            UnknownKind::Duplicate => "duplicate",
            UnknownKind::Other => "other",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ler_01_every_error_is_exactly_one_of_two_outcomes() {
        // This match has no wildcard: adding a third variant fails to compile here,
        // which is the point (BUILD_README rule 3).
        fn may_release(e: &LedgerError) -> bool {
            match e {
                LedgerError::DefinitelyRejected { .. } => true,
                LedgerError::OutcomeUnknown { .. } => false,
            }
        }
        let rejected = LedgerError::rejected(RejectionKind::LedgerRule, "Nonce mismatch");
        let unknown = LedgerError::unknown(UnknownKind::Timeout, "read timed out");
        assert!(rejected.nothing_happened() && may_release(&rejected));
        assert!(!unknown.nothing_happened() && !may_release(&unknown));
    }

    #[test]
    fn ler_01_the_kind_can_be_read_back() {
        let rejected = LedgerError::rejected(RejectionKind::Busy, "backpressure");
        assert_eq!(rejected.rejection_kind(), Some(RejectionKind::Busy));
        assert_eq!(rejected.unknown_kind(), None);
        let unknown = LedgerError::unknown(UnknownKind::Duplicate, "already submitted");
        assert_eq!(unknown.unknown_kind(), Some(UnknownKind::Duplicate));
        assert_eq!(unknown.rejection_kind(), None);
    }

    #[test]
    fn ler_01_display_names_the_outcome_and_kind() {
        assert_eq!(
            LedgerError::rejected(RejectionKind::StaleContract, "holding archived").to_string(),
            "definitely rejected (stale_contract): holding archived"
        );
        assert_eq!(
            LedgerError::unknown(UnknownKind::Unavailable, "503").to_string(),
            "outcome unknown (unavailable): 503"
        );
    }

    #[test]
    fn ler_03_a_duplicate_command_is_never_treated_as_nothing_happened() {
        let duplicate = LedgerError::unknown(UnknownKind::Duplicate, "DUPLICATE_COMMAND");
        assert!(
            !duplicate.nothing_happened(),
            "the first submission may have executed"
        );
        let busy = LedgerError::rejected(RejectionKind::Busy, "SEQUENCER_BACKPRESSURE");
        assert!(busy.nothing_happened(), "busy means nothing was committed");
    }

    #[test]
    fn ler_02_detail_is_bounded_on_a_character_boundary() {
        let long = "é".repeat(MAX_DETAIL_LEN); // 2 bytes each: twice the limit
        let e = LedgerError::unknown(UnknownKind::ServerError, long);
        assert!(e.detail().len() <= MAX_DETAIL_LEN);
        assert!(
            e.detail().chars().all(|c| c == 'é'),
            "no character was split"
        );
        let short = LedgerError::rejected(RejectionKind::NotFound, "gone");
        assert_eq!(short.detail(), "gone");
    }
}
