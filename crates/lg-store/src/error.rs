//! What a failed database call means (BUILD_README §4, §5 rule 7).
//!
//! The database enforces Liquid Gate's invariants itself (`migrations/0001_baseline.sql`):
//! unique keys, keys between rows, checks, the state machines, the append-only tables.
//! When a write breaks one, Postgres refuses it and nothing is written. This module
//! turns that refusal into a [`StoreError`], so no caller ever reads a Postgres code.
//!
//! Every failure is one of four, sorted by what the caller should do next:
//!
//! - [`StoreError::Refused`]: a rule said no; nothing was written. [`Rule`] says which
//!   kind of rule, and the constraint names the rule itself. The engine acts on the few
//!   it expects, listed in [`constraint`]: a repeated idempotency key, for example,
//!   returns the first payment instead of an error.
//! - [`StoreError::Retry`]: Postgres rolled the transaction back to stay consistent (a
//!   deadlock, a serialization failure, a lock or statement timeout). Nothing was
//!   written, so running the same transaction again is safe.
//! - [`StoreError::Unavailable`]: no connection, or it broke, or the commit's outcome
//!   is unknown. A write in flight may or may not have committed, so the caller fails
//!   closed (rule 7): it re-reads, or retries under the same idempotency key.
//! - [`StoreError::Other`]: anything else, which means a bug: a malformed query, or a
//!   value that doesn't decode.
//!
//! Only Postgres's short message is kept, never its detail: the detail can quote row
//! values, such as an API key's HMAC.

use std::fmt;

/// The constraint names the engine acts on. Each name lives here and in the migration;
/// test `dbe_03` checks that the migration still defines every one.
pub mod constraint {
    /// One agent, one idempotency key: a retried `pay()` gets the first payment back.
    pub const INTENT_IDEMPOTENCY_KEY: &str = "intents_idempotency_key";
    /// One live intent per delegation and nonce.
    pub const INTENT_LIVE_NONCE: &str = "intents_live_nonce";
    /// A holding has at most one live reservation.
    pub const HOLDING_RESERVED: &str = "reservations_holding_once";
    /// A budget hold is posted or voided at most once.
    pub const HOLD_SETTLED: &str = "budget_settlements_once";
    /// One job per kind and request.
    pub const JOB_REQUEST: &str = "jobs_request";
    /// An agent's request nonce is accepted once.
    pub const REQUEST_NONCE: &str = "request_nonces_once";
    /// One live delegation per agent per rail.
    pub const DELEGATION_LIVE: &str = "delegations_one_live_per_rail";
    /// One live delegation per agent key, per organisation and rail.
    pub const DELEGATION_LIVE_KEY: &str = "delegations_live_key";
    /// One address per receiver label, per organisation and rail.
    pub const RECEIVER_LABEL: &str = "receivers_label";
    /// One instrument per symbol, per rail.
    pub const INSTRUMENT_SYMBOL: &str = "instruments_symbol";
    /// One live rail account per organisation per rail.
    pub const RAIL_ACCOUNT_LIVE: &str = "rail_accounts_one_per_rail";
    /// One Arc transaction per relayer account nonce.
    pub const ARC_ACCOUNT_NONCE: &str = "submissions_arc_nonce";

    /// Every name above.
    pub const ALL: &[&str] = &[
        INTENT_IDEMPOTENCY_KEY,
        INTENT_LIVE_NONCE,
        HOLDING_RESERVED,
        HOLD_SETTLED,
        JOB_REQUEST,
        REQUEST_NONCE,
        DELEGATION_LIVE,
        DELEGATION_LIVE_KEY,
        RECEIVER_LABEL,
        INSTRUMENT_SYMBOL,
        RAIL_ACCOUNT_LIVE,
        ARC_ACCOUNT_NONCE,
    ];
}

/// How the migration's state-machine trigger names its refusals: `<table>_status_move`.
const STATUS_MOVE_SUFFIX: &str = "_status_move";

/// A failed database call, sorted by what the caller should do next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    /// A rule refused the write. Nothing was written.
    Refused {
        /// Which kind of rule.
        rule: Rule,
        /// The rule's name, when Postgres gives one (see [`constraint`]).
        constraint: Option<String>,
        /// Postgres's short message.
        message: String,
    },
    /// The transaction was rolled back to stay consistent. Nothing was written; running
    /// it again is safe.
    Retry(String),
    /// No usable connection, or the outcome of a commit is unknown. Fail closed.
    Unavailable(String),
    /// Anything else: a bug.
    Other(String),
}

impl StoreError {
    /// True when the rule named `name` refused the write.
    pub fn refused_by(&self, name: &str) -> bool {
        matches!(self, StoreError::Refused { constraint: Some(c), .. } if c == name)
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Refused {
                rule,
                constraint: Some(name),
                message,
            } => {
                write!(f, "refused ({rule}, {name}): {message}")
            }
            StoreError::Refused {
                rule,
                constraint: None,
                message,
            } => {
                write!(f, "refused ({rule}): {message}")
            }
            StoreError::Retry(message) => write!(f, "rolled back, safe to retry: {message}"),
            StoreError::Unavailable(message) => write!(f, "database unavailable: {message}"),
            StoreError::Other(message) => write!(f, "database error: {message}"),
        }
    }
}

impl std::error::Error for StoreError {}

/// Which kind of rule refused a write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// The value is taken: a unique key, or a one-live-row rule.
    Taken,
    /// A row it points at doesn't exist, or belongs to another organisation or rail.
    Unmatched,
    /// A value is out of range, missing, or inconsistent with another.
    Invalid,
    /// A status move its state machine doesn't allow.
    IllegalMove,
    /// A change to an append-only row or to a signed field.
    Immutable,
}

impl fmt::Display for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Rule::Taken => "taken",
            Rule::Unmatched => "unmatched",
            Rule::Invalid => "invalid",
            Rule::IllegalMove => "illegal move",
            Rule::Immutable => "immutable",
        })
    }
}

impl From<sqlx::Error> for StoreError {
    fn from(error: sqlx::Error) -> Self {
        match &error {
            sqlx::Error::Database(db) => {
                classify(db.code().as_deref(), db.constraint(), db.message())
            }
            sqlx::Error::Io(_)
            | sqlx::Error::Tls(_)
            | sqlx::Error::Protocol(_)
            | sqlx::Error::PoolTimedOut
            | sqlx::Error::PoolClosed
            | sqlx::Error::WorkerCrashed => StoreError::Unavailable(error.to_string()),
            _ => StoreError::Other(error.to_string()),
        }
    }
}

/// Sorts a Postgres error by its SQLSTATE code and constraint name. Pure, so it is
/// tested without a database.
fn classify(code: Option<&str>, constraint: Option<&str>, message: &str) -> StoreError {
    let refused = |rule| StoreError::Refused {
        rule,
        constraint: constraint.map(str::to_owned),
        message: message.to_owned(),
    };
    let Some(code) = code else {
        return StoreError::Other(message.to_owned());
    };
    match code {
        // Integrity rules (class 23).
        "23505" => refused(Rule::Taken),
        "23503" => refused(Rule::Unmatched),
        "23514" if constraint.is_some_and(|c| c.ends_with(STATUS_MOVE_SUFFIX)) => {
            refused(Rule::IllegalMove)
        }
        "23514" | "23502" => refused(Rule::Invalid),
        "23001" => refused(Rule::Immutable),
        // Rolled back to stay consistent: serialization failure, deadlock, lock not
        // available, statement timeout.
        "40001" | "40P01" | "55P03" | "57014" => StoreError::Retry(message.to_owned()),
        // The commit's outcome is unknown, the server is going away, or it's out of
        // connections.
        "40003" | "57P01" | "57P02" | "57P03" => StoreError::Unavailable(message.to_owned()),
        c if c.starts_with("08") || c.starts_with("53") => {
            StoreError::Unavailable(message.to_owned())
        }
        // A value Postgres can't hold (class 22): out of range, too long, malformed.
        c if c.starts_with("22") => refused(Rule::Invalid),
        _ => StoreError::Other(message.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIGRATION: &str = include_str!("../migrations/0001_baseline.sql");

    fn rule_of(code: &str, constraint: Option<&str>) -> Option<Rule> {
        match classify(Some(code), constraint, "m") {
            StoreError::Refused { rule, .. } => Some(rule),
            _ => None,
        }
    }

    #[test]
    fn dbe_01_each_kind_of_rule_is_its_own_refusal_and_can_be_named() {
        assert_eq!(
            rule_of("23505", Some("intents_idempotency_key")),
            Some(Rule::Taken)
        );
        assert_eq!(
            rule_of("23503", Some("intents_agent_id_fkey")),
            Some(Rule::Unmatched)
        );
        assert_eq!(rule_of("23514", Some("intents_batch")), Some(Rule::Invalid));
        assert_eq!(
            rule_of("23514", Some("intents_status_move")),
            Some(Rule::IllegalMove)
        );
        assert_eq!(rule_of("23502", None), Some(Rule::Invalid));
        assert_eq!(
            rule_of("23001", Some("decisions_append_only")),
            Some(Rule::Immutable)
        );
        assert_eq!(rule_of("22003", None), Some(Rule::Invalid));

        let duplicate = classify(
            Some("23505"),
            Some(constraint::INTENT_IDEMPOTENCY_KEY),
            "duplicate key value violates unique constraint",
        );
        assert!(duplicate.refused_by(constraint::INTENT_IDEMPOTENCY_KEY));
        assert!(!duplicate.refused_by(constraint::INTENT_LIVE_NONCE));
        assert_eq!(
            duplicate.to_string(),
            "refused (taken, intents_idempotency_key): duplicate key value violates unique constraint"
        );
    }

    #[test]
    fn dbe_02_rollbacks_retry_lost_connections_fail_closed_and_the_rest_is_a_bug() {
        for code in ["40001", "40P01", "55P03", "57014"] {
            assert_eq!(
                classify(Some(code), None, "m"),
                StoreError::Retry("m".into()),
                "{code}"
            );
        }
        for code in ["08006", "08003", "40003", "53300", "57P01", "57P03"] {
            assert_eq!(
                classify(Some(code), None, "m"),
                StoreError::Unavailable("m".into()),
                "{code}"
            );
        }
        assert_eq!(
            classify(Some("42601"), None, "m"),
            StoreError::Other("m".into())
        );
        assert_eq!(classify(None, None, "m"), StoreError::Other("m".into()));

        let reset = std::io::Error::new(std::io::ErrorKind::ConnectionReset, "reset");
        for error in [
            sqlx::Error::Io(reset),
            sqlx::Error::PoolTimedOut,
            sqlx::Error::PoolClosed,
        ] {
            assert!(matches!(
                StoreError::from(error),
                StoreError::Unavailable(_)
            ));
        }
        assert!(matches!(
            StoreError::from(sqlx::Error::RowNotFound),
            StoreError::Other(_)
        ));
    }

    #[test]
    fn dbe_03_every_named_constraint_exists_in_the_migration() {
        for name in constraint::ALL {
            let as_constraint = format!("CONSTRAINT {name} ");
            let as_index = format!("INDEX {name} ");
            assert!(
                crate::MIGRATOR.iter().any(|migration| {
                    migration.sql.contains(&as_constraint) || migration.sql.contains(&as_index)
                }),
                "{name} is not defined in any migration"
            );
        }
        let trigger_naming = format!("TG_TABLE_NAME || '{STATUS_MOVE_SUFFIX}'");
        assert!(
            MIGRATION.contains(&trigger_naming),
            "the status trigger's naming changed"
        );
    }
}
