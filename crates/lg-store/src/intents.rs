//! Intents: every signed payment, from admission to settlement (BUILD_README §3.4, §4).
//!
//! - [`insert`] stores a signed payment and its fees. A repeated request (same agent,
//!   same idempotency key, same signature) gets the first intent back; a different
//!   payment under a used key is refused. Signing is deterministic, so the SDK's retry
//!   of the same payment carries the same signature.
//! - The other functions move intents along their state machine
//!   (`pending → draining → executed | dropped`, and `draining → pending` on a
//!   requeue). Each changes only rows still in the state it expects (compare-and-set)
//!   and returns how many moved, so a caller that lost a race sees a smaller count,
//!   not an error. The database refuses any other move (trigger
//!   `intents_status_moves`).

use lg_core::Amount;
use sqlx::types::Uuid;
use sqlx::{PgConnection, Postgres, Transaction};

use crate::ids::{
    AgentId, DelegationId, InstrumentId, IntentId, OrganisationId, ReceiverId, SubmissionId,
};
use crate::{StoreError, units};

/// A signed payment to store. The signed fields kept elsewhere (sender, provider,
/// registration id, receiver address, instrument) are reached through the ids.
#[derive(Debug, Clone, Copy)]
pub struct NewIntent<'a> {
    /// The organisation paying.
    pub organisation: OrganisationId,
    /// The agent that signed.
    pub agent: AgentId,
    /// The rail, fixed by the receiver: `canton` or `arc`.
    pub rail: &'a str,
    /// The delegation the payment executes under.
    pub delegation: DelegationId,
    /// The receiver, from the allowlist.
    pub receiver: ReceiverId,
    /// The instrument paid.
    pub instrument: InstrumentId,
    /// The SDK's idempotency key for this payment.
    pub idempotency_key: &'a str,
    /// The delegation nonce the payment signs.
    pub nonce: i64,
    /// The amount, above zero.
    pub amount: Amount,
    /// The signed expiry, in microseconds since the epoch.
    pub expiry_micros: i64,
    /// The signed memo, 1 to 1024 bytes.
    pub memo: &'a str,
    /// The agent's signature over the canonical message.
    pub signature: &'a [u8],
    /// The signed fees, in signed order: at most 16, one per instrument.
    pub fees: &'a [(InstrumentId, Amount)],
}

/// What [`insert`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inserted {
    /// Stored as a new intent.
    New(IntentId),
    /// The same request again: here is the first intent.
    Repeat(IntentId),
    /// The agent used this idempotency key for a different payment, which is this
    /// intent. Nothing was stored.
    KeyReused(IntentId),
}

/// Stores a signed payment and its fees, in the caller's transaction (admission adds
/// the budget holds and the decision to the same one).
pub async fn insert(
    tx: &mut Transaction<'_, Postgres>,
    intent: &NewIntent<'_>,
) -> Result<Inserted, StoreError> {
    let id = sqlx::query_scalar!(
        "INSERT INTO intents (organisation_id, agent_id, rail, delegation_id, receiver_id,
                              instrument_id, idempotency_key, nonce, amount, expiry_micros,
                              memo, signature)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9::text::numeric, $10, $11, $12)
         ON CONFLICT ON CONSTRAINT intents_idempotency_key DO NOTHING
         RETURNING id",
        intent.organisation.0,
        intent.agent.0,
        intent.rail,
        intent.delegation.0,
        intent.receiver.0,
        intent.instrument.0,
        intent.idempotency_key,
        intent.nonce,
        units::to_db(intent.amount),
        intent.expiry_micros,
        intent.memo,
        intent.signature,
    )
    .fetch_optional(&mut **tx)
    .await?;

    let Some(id) = id else {
        let first = sqlx::query!(
            "SELECT id, signature FROM intents WHERE agent_id = $1 AND idempotency_key = $2",
            intent.agent.0,
            intent.idempotency_key,
        )
        .fetch_one(&mut **tx)
        .await?;
        let first_id = IntentId(first.id);
        return Ok(if first.signature == intent.signature {
            Inserted::Repeat(first_id)
        } else {
            Inserted::KeyReused(first_id)
        });
    };

    if !intent.fees.is_empty() {
        let mut seqs: Vec<i16> = Vec::with_capacity(intent.fees.len());
        let mut instruments: Vec<Uuid> = Vec::with_capacity(intent.fees.len());
        let mut amounts: Vec<String> = Vec::with_capacity(intent.fees.len());
        for (index, (instrument, amount)) in intent.fees.iter().enumerate() {
            // More than the schema allows is refused by its CHECK, not truncated here.
            seqs.push(i16::try_from(index).unwrap_or(i16::MAX));
            instruments.push(instrument.0);
            amounts.push(units::to_db(*amount));
        }
        sqlx::query!(
            "INSERT INTO intent_fees (intent_id, organisation_id, rail, seq, instrument_id, amount)
             SELECT $1::uuid, $2::uuid, $3::text, f.seq, f.instrument_id, f.amount::numeric
             FROM UNNEST($4::smallint[], $5::uuid[], $6::text[]) AS f(seq, instrument_id, amount)",
            id,
            intent.organisation.0,
            intent.rail,
            seqs.as_slice(),
            instruments.as_slice(),
            amounts.as_slice(),
        )
        .execute(&mut **tx)
        .await?;
    }
    Ok(Inserted::New(IntentId(id)))
}

/// Moves pending intents into a batch (A3.1): `pending → draining`, naming the
/// submission. Intents no longer pending are left alone.
pub async fn take_into_batch(
    conn: &mut PgConnection,
    batch: SubmissionId,
    intents: &[IntentId],
) -> Result<u64, StoreError> {
    let ids: Vec<Uuid> = intents.iter().map(|intent| intent.0).collect();
    let moved = sqlx::query!(
        "UPDATE intents SET status = 'draining', submission_id = $1
         WHERE id = ANY($2) AND status = 'pending'",
        batch.0,
        ids.as_slice(),
    )
    .execute(conn)
    .await?;
    Ok(moved.rows_affected())
}

/// Puts a definitely rejected batch's intents back (A3.5): `draining → pending`, with
/// the batch cleared. Holds and reservations stay. `counted`: the refusal may have been
/// about one of these payments, so it is one more attempt; a busy ledger isn't.
pub async fn requeue_batch(
    conn: &mut PgConnection,
    batch: SubmissionId,
    counted: bool,
) -> Result<u64, StoreError> {
    let moved = sqlx::query!(
        "UPDATE intents SET status = 'pending', submission_id = NULL,
                            attempts = attempts + $2::int
         WHERE submission_id = $1 AND status = 'draining'",
        batch.0,
        i32::from(counted),
    )
    .execute(conn)
    .await?;
    Ok(moved.rows_affected())
}

/// Marks intents of a batch as executed: `draining → executed`.
pub async fn mark_executed(
    conn: &mut PgConnection,
    batch: SubmissionId,
    intents: &[IntentId],
) -> Result<u64, StoreError> {
    let ids: Vec<Uuid> = intents.iter().map(|intent| intent.0).collect();
    let moved = sqlx::query!(
        "UPDATE intents SET status = 'executed', settled_at = now()
         WHERE submission_id = $1 AND id = ANY($2) AND status = 'draining'",
        batch.0,
        ids.as_slice(),
    )
    .execute(conn)
    .await?;
    Ok(moved.rows_affected())
}

/// Drops intents that are pending or draining, with a reason code (`expired`,
/// `agent_revoked`, …). Executed and already dropped intents are left alone.
pub async fn drop_intents(
    conn: &mut PgConnection,
    intents: &[IntentId],
    reason: &str,
) -> Result<u64, StoreError> {
    let ids: Vec<Uuid> = intents.iter().map(|intent| intent.0).collect();
    let moved = sqlx::query!(
        "UPDATE intents SET status = 'dropped', drop_reason = $2, settled_at = now()
         WHERE id = ANY($1) AND status IN ('pending', 'draining')",
        ids.as_slice(),
        reason,
    )
    .execute(conn)
    .await?;
    Ok(moved.rows_affected())
}
