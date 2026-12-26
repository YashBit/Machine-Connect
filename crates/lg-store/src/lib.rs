//! lg-store: the Postgres side of Liquid Gate (BUILD_README §4).
//!
//! - `migrations/`: `0001_baseline.sql` has every table, with every invariant written as a
//!   constraint or a trigger, so the database itself refuses what must never happen
//!   (P1): a second payment under one idempotency key, two live intents on one nonce,
//!   a hold settled twice, a status move the state machine doesn't allow. Later
//!   migrations add to it, never change it (D43): `0002` (decisions by payment id),
//!   `0003` (signing requests and the organisation's key), `0004` (agents and deposits).
//! - [`MIGRATOR`]: those migrations, embedded at compile time. `lg-runtime` runs it at
//!   start-up; the L1 tests run it on each fresh database.
//! - [`error`]: what a refusal means, as a [`StoreError`] the engine can act on.
//! - [`ids`]: a type per table's id, so ids can't be swapped by mistake.
//! - The repositories: [`budgets`] (holds checked under a row lock), [`intents`]
//!   (signed payments and their state machine), [`reservations`] (Canton holdings,
//!   all or none), [`decisions`] (the record, and a payment found by its payment id),
//!   [`jobs`] (background steps, once per request, each held by one worker at a
//!   time), [`submissions`] (every ledger write and its log: the prepare guard and the
//!   write-ahead), [`organisations`] (with their first owner), [`api_keys`] (stored only
//!   as an HMAC), [`rail_accounts`] (the organisation's account on a rail, and its key),
//!   [`signing_requests`] (what only the organisation can sign, and its signature),
//!   [`instruments`] (what we list), [`agents`] (each with its delegation), [`receivers`]
//!   (the allowlist).
//! - [`admission`]: what admission reads, and the lock on the agent's delegation that makes
//!   its payments go one at a time (milestone 8, ADR 0008).
//! - [`drains`]: what the drain reads, and its lock on the delegations it sends for
//!   (milestone 9, ADR 0010).
//! - [`request_nonces`]: an agent's request nonce, spent once while its timestamp is fresh.
//! - [`lease`]: who holds a job or a submission, and until when, by the database's
//!   clock.
//!
//! Queries are checked against the dev database as the crate builds; CI checks them
//! against the saved query data in `.sqlx/` instead (`dev/README.md`).
//!
//! Rules this crate keeps: it never holds a transaction open across a ledger call
//! (BUILD_README §5 rule 2); amounts never become floats, and cross the database as
//! text in exactly one place (rule 4); and it holds no business rule beyond the
//! invariants (P4: `lg-engine` decides).

use sqlx::migrate::Migrator;

pub mod admission;
pub mod agents;
pub mod api_keys;
pub mod budgets;
pub mod decisions;
pub mod drains;
pub mod error;
pub mod ids;
pub mod instruments;
pub mod intents;
pub mod jobs;
pub mod lease;
pub mod organisations;
pub mod rail_accounts;
pub mod receivers;
pub mod request_nonces;
pub mod reservations;
pub mod signing_requests;
pub mod submissions;
mod units;

pub use error::{Rule, StoreError, constraint};
// The engine opens transactions on the pool without naming sqlx itself.
pub use sqlx::Error as SqlxError;
pub use sqlx::types::Uuid;
pub use sqlx::{PgConnection, PgPool, Postgres, Transaction};

/// Every migration in `migrations/`, embedded at compile time. A migration never
/// changes once it is merged into `main`; a later change is a new migration.
pub static MIGRATOR: Migrator = sqlx::migrate!();

#[cfg(test)]
mod tests {
    use super::MIGRATOR;

    #[test]
    fn mig_02_migrations_are_numbered_without_gaps_and_each_runs_in_a_transaction() {
        let mut count: i64 = 0;
        for migration in MIGRATOR.iter() {
            count += 1;
            assert_eq!(
                migration.version, count,
                "{} is out of sequence",
                migration.description
            );
            assert!(
                !migration.no_tx,
                "{} must run in a transaction",
                migration.description
            );
        }
        assert!(count >= 1, "no migrations found");
        let first = MIGRATOR.iter().next().map(|m| m.description.to_string());
        assert_eq!(first.as_deref(), Some("baseline"));
    }
}
