//! What admission reads (BUILD_README §3.4 A2; ADR 0008), and the lock that makes one
//! agent's payments on a rail go one at a time (D89).
//!
//! Only reads, plus that lock. What admission writes goes through [`crate::intents`],
//! [`crate::budgets`] and [`crate::decisions`]; deciding is the engine's job (P4).
//!
//! - [`delegation`] and [`instrument`] run before anything is authenticated (D86), on any
//!   connection.
//! - [`lock_delegation`] takes the delegation's row lock inside admission's transaction
//!   and reads everything about the agent that the checks need, with the database's
//!   clock (rule 8). The lock lasts until the transaction ends.
//! - [`earlier_signature`], [`receiver`], [`budget`] and [`recent_duplicate`] then run
//!   under that lock.

use lg_core::Amount;
use sqlx::{PgConnection, Postgres, Transaction};

use crate::ids::{AgentId, BudgetId, DelegationId, InstrumentId, OrganisationId, ReceiverId};
use crate::{StoreError, units};

/// A delegation found by its registration id: whose it is, and the key that signs
/// under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delegation {
    /// The delegation.
    pub id: DelegationId,
    /// The organisation that granted it.
    pub organisation: OrganisationId,
    /// The agent it was granted to.
    pub agent: AgentId,
    /// The agent's public key, as registered (DER hex).
    pub agent_key: String,
    /// The account it pays from (Canton: the party id).
    pub account: String,
}

/// The delegation registered under `registration_id` on `rail`, whatever its status.
pub async fn delegation(
    conn: &mut PgConnection,
    rail: &str,
    registration_id: &str,
) -> Result<Option<Delegation>, StoreError> {
    let row = sqlx::query!(
        "SELECT d.id, d.organisation_id, d.agent_id, d.agent_key, r.ledger_ref
         FROM delegations d
         JOIN rail_accounts r ON r.id = d.rail_account_id
         WHERE d.rail = $1 AND d.registration_id = $2",
        rail,
        registration_id,
    )
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|row| Delegation {
        id: DelegationId(row.id),
        organisation: OrganisationId(row.organisation_id),
        agent: AgentId(row.agent_id),
        agent_key: row.agent_key,
        account: row.ledger_ref,
    }))
}

/// An instrument we list, as admission needs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListedInstrument {
    /// Its row.
    pub id: InstrumentId,
    /// Its decimals.
    pub decimals: u8,
}

/// The instrument on `rail` with this admin and ledger id, if we list it.
pub async fn instrument(
    conn: &mut PgConnection,
    rail: &str,
    admin: &str,
    ledger_id: &str,
) -> Result<Option<ListedInstrument>, StoreError> {
    let row = sqlx::query!(
        "SELECT id, decimals FROM instruments
         WHERE rail = $1 AND admin = $2 AND ledger_id = $3",
        rail,
        admin,
        ledger_id,
    )
    .fetch_optional(conn)
    .await?;
    row.map(|row| {
        Ok(ListedInstrument {
            id: InstrumentId(row.id),
            decimals: u8::try_from(row.decimals).map_err(|_| {
                StoreError::Other(format!("instrument decimals {} out of range", row.decimals))
            })?,
        })
    })
    .transpose()
}

/// What admission reads about the agent and its delegation, under the delegation's lock.
/// Statuses are as stored; the engine reads them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Locked {
    /// Now, by the database's clock, in microseconds since the epoch.
    pub now_micros: i64,
    /// `agents.status`.
    pub agent_status: String,
    /// `agents.max_expiry_seconds`.
    pub max_expiry_seconds: i32,
    /// `delegations.status`.
    pub delegation_status: String,
    /// `delegations.provider`.
    pub provider: String,
    /// `delegations.ledger_nonce`.
    pub ledger_nonce: i64,
    /// The party the delegation pays from (`rail_accounts.ledger_ref`).
    pub sender: String,
    /// `rail_accounts.status`.
    pub account_status: String,
    /// The highest nonce among the delegation's pending and draining intents.
    pub highest_live_nonce: Option<i64>,
    /// How many of the delegation's intents are pending or draining.
    pub live_count: i64,
}

/// Locks the delegation's row for the rest of `tx` (D89) and reads what the checks need.
/// A second admission for the same agent on the same rail waits here until `tx` ends.
pub async fn lock_delegation(
    tx: &mut Transaction<'_, Postgres>,
    delegation: DelegationId,
) -> Result<Locked, StoreError> {
    let row = sqlx::query!(
        r#"SELECT (extract(epoch FROM now()) * 1000000)::bigint AS "now_micros!",
                  a.status AS agent_status,
                  a.max_expiry_seconds,
                  d.status AS delegation_status,
                  d.provider,
                  d.ledger_nonce,
                  r.ledger_ref AS sender,
                  r.status AS account_status
           FROM delegations d
           JOIN agents a ON a.organisation_id = d.organisation_id AND a.id = d.agent_id
           JOIN rail_accounts r
             ON r.organisation_id = d.organisation_id AND r.id = d.rail_account_id
           WHERE d.id = $1
           FOR UPDATE OF d"#,
        delegation.0,
    )
    .fetch_one(&mut **tx)
    .await?;
    let live = sqlx::query!(
        r#"SELECT max(nonce) AS "highest?", count(*) AS "live!"
           FROM intents
           WHERE delegation_id = $1 AND status IN ('pending', 'draining')"#,
        delegation.0,
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(Locked {
        now_micros: row.now_micros,
        agent_status: row.agent_status,
        max_expiry_seconds: row.max_expiry_seconds,
        delegation_status: row.delegation_status,
        provider: row.provider,
        ledger_nonce: row.ledger_nonce,
        sender: row.sender,
        account_status: row.account_status,
        highest_live_nonce: live.highest,
        live_count: live.live,
    })
}

/// The signature of the payment this agent already sent under `idempotency_key`, as its
/// decision recorded it (`decisions.request`, D87): `None` if there is no decision yet,
/// an empty string if the decision kept no signature.
pub async fn earlier_signature(
    conn: &mut PgConnection,
    agent: AgentId,
    idempotency_key: &str,
) -> Result<Option<String>, StoreError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT COALESCE(request ->> 'signature', '') AS "signature!"
           FROM decisions
           WHERE agent_id = $1 AND idempotency_key = $2"#,
        agent.0,
        idempotency_key,
    )
    .fetch_optional(conn)
    .await?)
}

/// The receiver at `address` on the organisation's allowlist for `rail`, unless removed.
pub async fn receiver(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    rail: &str,
    address: &str,
) -> Result<Option<ReceiverId>, StoreError> {
    let id = sqlx::query_scalar!(
        "SELECT id FROM receivers
         WHERE organisation_id = $1 AND rail = $2 AND address = $3 AND removed_at IS NULL",
        organisation.0,
        rail,
        address,
    )
    .fetch_optional(conn)
    .await?;
    Ok(id.map(ReceiverId))
}

/// An agent's budget in one instrument, as admission needs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentBudget {
    /// The budget.
    pub id: BudgetId,
    /// How far back the duplicate check looks; 0 turns it off.
    pub duplicate_window_seconds: i32,
}

/// The agent's budget for `instrument`, if it has one.
pub async fn budget(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    agent: AgentId,
    instrument: InstrumentId,
) -> Result<Option<AgentBudget>, StoreError> {
    let row = sqlx::query!(
        "SELECT id, duplicate_window_seconds FROM budgets
         WHERE organisation_id = $1 AND agent_id = $2 AND instrument_id = $3",
        organisation.0,
        agent.0,
        instrument.0,
    )
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|row| AgentBudget {
        id: BudgetId(row.id),
        duplicate_window_seconds: row.duplicate_window_seconds,
    }))
}

/// True when the agent has an intent, not dropped, with the same receiver, amount and
/// memo, made in the last `window_seconds` by the database's clock (D95). A window of 0
/// or less turns the check off.
pub async fn recent_duplicate(
    conn: &mut PgConnection,
    agent: AgentId,
    receiver: ReceiverId,
    amount: Amount,
    memo: &str,
    window_seconds: i32,
) -> Result<bool, StoreError> {
    if window_seconds <= 0 {
        return Ok(false);
    }
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM intents
               WHERE agent_id = $1 AND receiver_id = $2
                 AND amount = $3::text::numeric AND memo = $4
                 AND status <> 'dropped'
                 AND created_at > now() - $5::bigint * interval '1 second') AS "found!""#,
        agent.0,
        receiver.0,
        units::to_db(amount),
        memo,
        i64::from(window_seconds),
    )
    .fetch_one(conn)
    .await?)
}
