//! What the drain reads (BUILD_README §3.4 A3 and A4; ADR 0010): accounts with payments
//! waiting, one account's waiting payments under lock, and a batch's payments.
//!
//! Only reads, plus the lock. What the drain writes goes through [`crate::submissions`],
//! [`crate::intents`], [`crate::budgets`], [`crate::reservations`] and [`crate::agents`];
//! deciding is the engine's job (P4).

use std::collections::{HashMap, HashSet};

use lg_core::Amount;
use sqlx::types::Uuid;
use sqlx::{PgConnection, Postgres, Transaction};

use crate::agents::{AgentStatus, DelegationStatus};
use crate::ids::{DelegationId, InstrumentId, IntentId, OrganisationId, SubmissionId};
use crate::instruments::{Instrument, decimals};
use crate::{StoreError, units};

/// An account with payments waiting to be sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingAccount {
    /// Whose.
    pub organisation: OrganisationId,
    /// The account they pay from (Canton: the party id).
    pub account: String,
}

/// Up to `limit` Canton accounts with a pending intent whose delegation has nothing in
/// flight, the longest waiting first.
pub async fn waiting_accounts(
    conn: &mut PgConnection,
    limit: i64,
) -> Result<Vec<WaitingAccount>, StoreError> {
    let rows = sqlx::query!(
        "SELECT i.organisation_id, r.ledger_ref
         FROM intents i
         JOIN delegations d ON d.id = i.delegation_id
         JOIN rail_accounts r ON r.id = d.rail_account_id
         WHERE i.status = 'pending' AND i.rail = 'canton'
           AND NOT EXISTS (SELECT 1 FROM intents f
                           WHERE f.delegation_id = i.delegation_id AND f.status = 'draining')
         GROUP BY i.organisation_id, r.ledger_ref
         ORDER BY min(i.created_at)
         LIMIT $1",
        limit,
    )
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| WaitingAccount {
            organisation: OrganisationId(row.organisation_id),
            account: row.ledger_ref,
        })
        .collect())
}

/// The organisation's pending Canton intents now. The drain takes them before it reads the
/// ledger and sends no others in that pass: whatever they rely on, a delegation or a
/// reserved holding, was on the ledger before that read.
pub async fn waiting_intents(
    conn: &mut PgConnection,
    organisation: OrganisationId,
) -> Result<HashSet<IntentId>, StoreError> {
    let ids = sqlx::query_scalar!(
        "SELECT id FROM intents
         WHERE organisation_id = $1 AND rail = 'canton' AND status = 'pending'",
        organisation.0,
    )
    .fetch_all(conn)
    .await?;
    Ok(ids.into_iter().map(IntentId).collect())
}

/// The instruments an organisation's pending intents spend, amounts and fees.
pub async fn waiting_instruments(
    conn: &mut PgConnection,
    organisation: OrganisationId,
) -> Result<Vec<Instrument>, StoreError> {
    let rows = sqlx::query!(
        r#"SELECT n.id, n.symbol, n.admin AS "admin!", n.ledger_id, n.decimals
           FROM instruments n
           WHERE n.rail = 'canton' AND n.id IN (
               SELECT instrument_id FROM intents
               WHERE organisation_id = $1 AND rail = 'canton' AND status = 'pending'
               UNION
               SELECT f.instrument_id FROM intent_fees f
               JOIN intents i ON i.id = f.intent_id
               WHERE i.organisation_id = $1 AND i.rail = 'canton' AND i.status = 'pending')
           ORDER BY n.id"#,
        organisation.0,
    )
    .fetch_all(conn)
    .await?;
    rows.into_iter()
        .map(|row| {
            Ok(Instrument {
                id: InstrumentId(row.id),
                symbol: row.symbol,
                admin: row.admin,
                ledger_id: row.ledger_id,
                decimals: decimals(row.decimals)?,
            })
        })
        .collect()
}

/// A payment waiting to be sent: every signed field, gathered from the rows they live in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingIntent {
    /// The intent.
    pub id: IntentId,
    /// The delegation it executes under.
    pub delegation: DelegationId,
    /// What its signature is bound to.
    pub registration_id: String,
    /// The provider it names.
    pub provider: String,
    /// `agents.status`.
    pub agent_status: AgentStatus,
    /// `delegations.status`.
    pub delegation_status: DelegationStatus,
    /// The receiver's address.
    pub receiver: String,
    /// What it pays in.
    pub instrument: Instrument,
    /// How much.
    pub amount: Amount,
    /// The nonce it signs.
    pub nonce: i64,
    /// When its signature expires, in microseconds since the epoch.
    pub expiry_micros: i64,
    /// Its memo.
    pub memo: String,
    /// The agent's signature, DER.
    pub signature: Vec<u8>,
    /// How many batches it was in that the ledger refused.
    pub attempts: i32,
    /// The fees it signs, in signed order.
    pub fees: Vec<(Instrument, Amount)>,
}

/// One account's waiting payments, and now by the database's clock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    /// Now, in microseconds since the epoch.
    pub now_micros: i64,
    /// The payments, grouped by delegation, each delegation's in nonce order.
    pub intents: Vec<WaitingIntent>,
}

/// Locks the organisation's Canton delegations that have payments waiting and nothing in
/// flight, and reads those payments. A delegation another drain or an admission holds is
/// skipped, not waited for: the next pass gets it. The locks last until `tx` ends.
pub async fn lock_waiting(
    tx: &mut Transaction<'_, Postgres>,
    organisation: OrganisationId,
) -> Result<Waiting, StoreError> {
    let locked: Vec<Uuid> = sqlx::query_scalar!(
        "SELECT d.id FROM delegations d
         WHERE d.organisation_id = $1 AND d.rail = 'canton'
           AND EXISTS (SELECT 1 FROM intents i
                       WHERE i.delegation_id = d.id AND i.status = 'pending')
         ORDER BY d.id
         FOR UPDATE OF d SKIP LOCKED",
        organisation.0,
    )
    .fetch_all(&mut **tx)
    .await?;
    // A second statement, so it sees what a drain that just let go of a lock committed.
    let rows = sqlx::query!(
        r#"SELECT i.id, i.delegation_id, d.registration_id, d.provider,
                  a.status AS agent_status, d.status AS delegation_status,
                  r.address, i.instrument_id, n.symbol, n.admin AS "admin!", n.ledger_id,
                  n.decimals, i.amount::text AS "amount!", i.nonce, i.expiry_micros, i.memo,
                  i.signature, i.attempts
           FROM intents i
           JOIN delegations d ON d.id = i.delegation_id
           JOIN agents a ON a.id = i.agent_id
           JOIN receivers r ON r.id = i.receiver_id
           JOIN instruments n ON n.id = i.instrument_id
           WHERE i.delegation_id = ANY($1) AND i.status = 'pending'
             AND NOT EXISTS (SELECT 1 FROM intents f
                             WHERE f.delegation_id = i.delegation_id AND f.status = 'draining')
           ORDER BY i.delegation_id, i.nonce"#,
        locked.as_slice(),
    )
    .fetch_all(&mut **tx)
    .await?;
    let ids: Vec<Uuid> = rows.iter().map(|row| row.id).collect();
    let mut fees = fees_of(tx, &ids).await?;
    let now_micros = sqlx::query_scalar!(
        r#"SELECT (extract(epoch FROM now()) * 1000000)::bigint AS "now_micros!""#
    )
    .fetch_one(&mut **tx)
    .await?;
    let intents = rows
        .into_iter()
        .map(|row| {
            Ok(WaitingIntent {
                id: IntentId(row.id),
                delegation: DelegationId(row.delegation_id),
                registration_id: row.registration_id,
                provider: row.provider,
                agent_status: AgentStatus::from_db(&row.agent_status)?,
                delegation_status: DelegationStatus::from_db(&row.delegation_status)?,
                receiver: row.address,
                instrument: Instrument {
                    id: InstrumentId(row.instrument_id),
                    symbol: row.symbol,
                    admin: row.admin,
                    ledger_id: row.ledger_id,
                    decimals: decimals(row.decimals)?,
                },
                amount: units::from_db(&row.amount)?,
                nonce: row.nonce,
                expiry_micros: row.expiry_micros,
                memo: row.memo,
                signature: row.signature,
                attempts: row.attempts,
                fees: fees.remove(&row.id).unwrap_or_default(),
            })
        })
        .collect::<Result<Vec<_>, StoreError>>()?;
    Ok(Waiting {
        now_micros,
        intents,
    })
}

/// The fees of each of `intents`, in signed order.
async fn fees_of(
    conn: &mut PgConnection,
    intents: &[Uuid],
) -> Result<HashMap<Uuid, Vec<(Instrument, Amount)>>, StoreError> {
    let rows = sqlx::query!(
        r#"SELECT f.intent_id, f.instrument_id, n.symbol, n.admin AS "admin!", n.ledger_id,
                  n.decimals, f.amount::text AS "amount!"
           FROM intent_fees f
           JOIN instruments n ON n.id = f.instrument_id
           WHERE f.intent_id = ANY($1)
           ORDER BY f.intent_id, f.seq"#,
        intents,
    )
    .fetch_all(conn)
    .await?;
    let mut fees: HashMap<Uuid, Vec<(Instrument, Amount)>> = HashMap::new();
    for row in rows {
        let instrument = Instrument {
            id: InstrumentId(row.instrument_id),
            symbol: row.symbol,
            admin: row.admin,
            ledger_id: row.ledger_id,
            decimals: decimals(row.decimals)?,
        };
        fees.entry(row.intent_id)
            .or_default()
            .push((instrument, units::from_db(&row.amount)?));
    }
    Ok(fees)
}

/// A payment in a batch that hasn't settled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrainingIntent {
    /// The intent.
    pub id: IntentId,
    /// The delegation it executes under.
    pub delegation: DelegationId,
    /// What its signature is bound to.
    pub registration_id: String,
    /// The account it pays from.
    pub account: String,
    /// The nonce it signs.
    pub nonce: i64,
    /// How many batches it was in that the ledger refused.
    pub attempts: i32,
}

/// The payments of `batch` still draining, by delegation and nonce.
pub async fn draining(
    conn: &mut PgConnection,
    batch: SubmissionId,
) -> Result<Vec<DrainingIntent>, StoreError> {
    let rows = sqlx::query!(
        "SELECT i.id, i.delegation_id, d.registration_id, r.ledger_ref, i.nonce, i.attempts
         FROM intents i
         JOIN delegations d ON d.id = i.delegation_id
         JOIN rail_accounts r ON r.id = d.rail_account_id
         WHERE i.submission_id = $1 AND i.status = 'draining'
         ORDER BY i.delegation_id, i.nonce",
        batch.0,
    )
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| DrainingIntent {
            id: IntentId(row.id),
            delegation: DelegationId(row.delegation_id),
            registration_id: row.registration_id,
            account: row.ledger_ref,
            nonce: row.nonce,
            attempts: row.attempts,
        })
        .collect())
}

/// Locks these delegations until the caller's transaction ends, in id order: the lock
/// admission takes (D89), so no payment joins a chain while it is being settled.
pub async fn lock_delegations(
    conn: &mut PgConnection,
    delegations: &[DelegationId],
) -> Result<(), StoreError> {
    let ids: Vec<Uuid> = delegations.iter().map(|delegation| delegation.0).collect();
    sqlx::query_scalar!(
        "SELECT id FROM delegations WHERE id = ANY($1) ORDER BY id FOR UPDATE",
        ids.as_slice(),
    )
    .fetch_all(conn)
    .await?;
    Ok(())
}

/// The delegation's pending payments that sign a nonce after `nonce`: the ones that can't
/// execute once that payment is dropped.
pub async fn pending_after(
    conn: &mut PgConnection,
    delegation: DelegationId,
    nonce: i64,
) -> Result<Vec<IntentId>, StoreError> {
    let ids = sqlx::query_scalar!(
        "SELECT id FROM intents
         WHERE delegation_id = $1 AND status = 'pending' AND nonce > $2
         ORDER BY nonce",
        delegation.0,
        nonce,
    )
    .fetch_all(conn)
    .await?;
    Ok(ids.into_iter().map(IntentId).collect())
}
