//! Decisions: the testbed record of every admission decision (BUILD_README §1, §4), and
//! how a payment is found by the id the SDK gave it (decision D48, migration 0002).
//!
//! - [`record`] writes one decision, in admission's transaction. The table is
//!   append-only; a repeated request (same agent, same payment id) finds the first
//!   decision and writes nothing.
//! - [`find_payment`] is the store's half of `payment_status`: a refused payment is only
//!   a decision, an admitted one is a decision and its intent.

use lg_core::{Amount, Reason};
use sqlx::{PgConnection, Postgres, Transaction};

use crate::ids::{AgentId, IntentId, OrganisationId};
use crate::{StoreError, units};

/// What admission decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Admitted as this intent.
    Admitted(IntentId),
    /// Refused, for this reason. Nothing else was written.
    Refused(Reason),
}

/// One decision to record.
#[derive(Debug, Clone, Copy)]
pub struct NewDecision<'a> {
    /// The organisation.
    pub organisation: OrganisationId,
    /// The agent that asked.
    pub agent: AgentId,
    /// The SDK's payment id, which is also its idempotency key.
    pub idempotency_key: &'a str,
    /// The rail, when admission got far enough to know it.
    pub rail: Option<&'a str>,
    /// What was decided.
    pub outcome: Outcome,
    /// What the agent asked for, as JSON text (the testbed's data).
    pub request_json: &'a str,
    /// The model's self-reported name, if the SDK sent one.
    pub model: Option<&'a str>,
}

/// Records a decision. Returns `false` when this agent already has a decision under this
/// payment id: the first one stands.
pub async fn record(
    tx: &mut Transaction<'_, Postgres>,
    decision: &NewDecision<'_>,
) -> Result<bool, StoreError> {
    let (outcome, intent, reason) = match decision.outcome {
        Outcome::Admitted(intent) => ("admitted", Some(intent.0), None),
        Outcome::Refused(reason) => ("refused", None, Some(reason.code())),
    };
    let done = sqlx::query!(
        "INSERT INTO decisions (organisation_id, agent_id, idempotency_key, intent_id, rail,
                                outcome, reason, request, model)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8::text::jsonb, $9)
         ON CONFLICT (agent_id, idempotency_key) DO NOTHING",
        decision.organisation.0,
        decision.agent.0,
        decision.idempotency_key,
        intent,
        decision.rail,
        outcome,
        reason,
        decision.request_json,
        decision.model,
    )
    .execute(&mut **tx)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// What the store knows about one payment, by its payment id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaymentRecord {
    /// Admitted (with its intent's state below) or refused (with the reason).
    pub refused: Option<Reason>,
    /// The intent's status (`pending`, `draining`, `executed`, `dropped`), when admitted.
    pub intent_status: Option<String>,
    /// Why the intent was dropped, when it was.
    pub drop_reason: Option<Reason>,
    /// The receiver's address, when admitted.
    pub receiver: Option<String>,
    /// The amount in base units, when admitted.
    pub amount: Option<Amount>,
    /// The memo, when admitted.
    pub memo: Option<String>,
    /// The payment instrument's decimals, when admitted: to show the amount as text.
    pub decimals: Option<u8>,
}

/// Finds the payment `agent` made under `idempotency_key`, or `None` if Liquid Gate has
/// never seen it.
pub async fn find_payment(
    conn: &mut PgConnection,
    agent: AgentId,
    idempotency_key: &str,
) -> Result<Option<PaymentRecord>, StoreError> {
    let row = sqlx::query!(
        r#"SELECT d.reason,
                  i.status AS "intent_status?",
                  i.drop_reason AS "drop_reason?",
                  r.address AS "receiver?",
                  i.amount::text AS "amount?",
                  i.memo AS "memo?",
                  n.decimals AS "decimals?"
           FROM decisions d
           LEFT JOIN intents i ON i.id = d.intent_id
           LEFT JOIN receivers r ON r.id = i.receiver_id
           LEFT JOIN instruments n ON n.id = i.instrument_id
           WHERE d.agent_id = $1 AND d.idempotency_key = $2"#,
        agent.0,
        idempotency_key,
    )
    .fetch_optional(conn)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    Ok(Some(PaymentRecord {
        refused: row.reason.as_deref().map(known_reason).transpose()?,
        intent_status: row.intent_status,
        drop_reason: row.drop_reason.as_deref().map(known_reason).transpose()?,
        receiver: row.receiver,
        amount: row.amount.as_deref().map(units::from_db).transpose()?,
        memo: row.memo,
        decimals: row
            .decimals
            .map(|decimals| {
                u8::try_from(decimals).map_err(|_| {
                    StoreError::Other(format!("instrument decimals {decimals} out of range"))
                })
            })
            .transpose()?,
    }))
}

/// A stored reason code back as a [`Reason`]; an unknown one is a bug.
fn known_reason(code: &str) -> Result<Reason, StoreError> {
    Reason::from_code(code)
        .ok_or_else(|| StoreError::Other(format!("unknown reason code {code:?}")))
}
