//! Reservations: our lock on Canton holdings for one intent (BUILD_README §3.5, §4).
//!
//! Ported from wallet-backend's `holding_input_reservations.py`, with its weaknesses
//! removed (decision D38): a reservation follows its intent instead of expiring by the
//! clock, its state is a column instead of a magic command id, and no row is ever
//! deleted, so a consumed holding stays blocked for good and no cooldown is needed.
//!
//! - [`reserve`] locks every holding of a list for one intent, or none of them: if any
//!   is already reserved, nothing is written and the caller picks other holdings.
//! - [`replace`] swaps a holding the ledger no longer has for another, atomically (A3.2).
//! - [`settle`] consumes an intent's reservations when it executes, or releases them
//!   when it is dropped. A released holding can be reserved again.
//! - [`blocked`] says which of some holdings are taken, so admission can skip them.

use lg_core::Amount;
use sqlx::{Connection, PgConnection, Postgres, Transaction};

use crate::ids::{InstrumentId, IntentId, OrganisationId};
use crate::{StoreError, constraint, units};

/// One holding to lock: its contract id and the amount it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holding {
    /// The holding's contract id on the ledger.
    pub cid: String,
    /// What it holds, in base units of the reservation's instrument.
    pub amount: Amount,
}

/// What [`reserve`] or [`replace`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reserved {
    /// Every holding is now locked for the intent.
    Done,
    /// At least one holding was already taken: nothing was written.
    Taken,
}

/// How an intent's reservations end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReservationEnd {
    /// The intent executed: its holdings are spent.
    Consumed,
    /// The intent was dropped: its holdings are free again.
    Released,
}

impl ReservationEnd {
    fn status(self) -> &'static str {
        match self {
            ReservationEnd::Consumed => "consumed",
            ReservationEnd::Released => "released",
        }
    }
}

/// Locks every holding in `holdings` for `intent`, or none (A2, in admission's
/// transaction). A taken holding rolls back only this step, through a savepoint, so the
/// caller's transaction carries on.
pub async fn reserve(
    tx: &mut Transaction<'_, Postgres>,
    organisation: OrganisationId,
    intent: IntentId,
    instrument: InstrumentId,
    holdings: &[Holding],
) -> Result<Reserved, StoreError> {
    let cids: Vec<String> = holdings.iter().map(|h| h.cid.clone()).collect();
    let amounts: Vec<String> = holdings.iter().map(|h| units::to_db(h.amount)).collect();
    let mut step = Connection::begin(&mut **tx).await?;
    let inserted = sqlx::query!(
        "INSERT INTO reservations (organisation_id, intent_id, instrument_id, holding_cid, amount)
         SELECT $1::uuid, $2::uuid, $3::uuid, h.cid, h.amount::numeric
         FROM UNNEST($4::text[], $5::text[]) AS h(cid, amount)",
        organisation.0,
        intent.0,
        instrument.0,
        cids.as_slice(),
        amounts.as_slice(),
    )
    .execute(&mut *step)
    .await;
    finish_step(step, inserted.map(|_| ())).await
}

/// Swaps `old_cid`, a holding of a reserved intent that the ledger no longer has, for
/// `new` (A3.2): the old one becomes `replaced`, the new one `reserved`, for the same
/// intent and instrument. Both or neither.
pub async fn replace(
    tx: &mut Transaction<'_, Postgres>,
    old_cid: &str,
    new: &Holding,
) -> Result<Reserved, StoreError> {
    let mut step = Connection::begin(&mut **tx).await?;
    let swapped = sqlx::query!(
        "WITH old AS (
             UPDATE reservations SET status = 'replaced', settled_at = now()
             WHERE holding_cid = $1 AND status = 'reserved'
             RETURNING organisation_id, intent_id, instrument_id
         )
         INSERT INTO reservations (organisation_id, intent_id, instrument_id, holding_cid, amount)
         SELECT old.organisation_id, old.intent_id, old.instrument_id, $2, $3::text::numeric
         FROM old",
        old_cid,
        new.cid,
        units::to_db(new.amount),
    )
    .execute(&mut *step)
    .await;
    match swapped {
        Ok(done) if done.rows_affected() == 0 => {
            step.rollback().await?;
            Err(StoreError::Other(format!(
                "{old_cid} is not reserved: nothing to replace"
            )))
        }
        other => finish_step(step, other.map(|_| ())).await,
    }
}

/// Commits the savepoint when the step worked; rolls it back and answers `Taken` when a
/// holding was already reserved; passes any other error on.
async fn finish_step(
    step: Transaction<'_, Postgres>,
    outcome: Result<(), sqlx::Error>,
) -> Result<Reserved, StoreError> {
    match outcome.map_err(StoreError::from) {
        Ok(()) => {
            step.commit().await?;
            Ok(Reserved::Done)
        }
        Err(error) if error.refused_by(constraint::HOLDING_RESERVED) => {
            step.rollback().await?;
            Ok(Reserved::Taken)
        }
        Err(error) => Err(error),
    }
}

/// Ends every live reservation of `intent`. Returns how many it ended.
pub async fn settle(
    conn: &mut PgConnection,
    intent: IntentId,
    end: ReservationEnd,
) -> Result<u64, StoreError> {
    let done = sqlx::query!(
        "UPDATE reservations SET status = $2, settled_at = now()
         WHERE intent_id = $1 AND status = 'reserved'",
        intent.0,
        end.status(),
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected())
}

/// Which of `cids` can't be reserved now: reserved, consumed or replaced.
pub async fn blocked(conn: &mut PgConnection, cids: &[String]) -> Result<Vec<String>, StoreError> {
    let rows = sqlx::query_scalar!(
        "SELECT holding_cid FROM reservations
         WHERE holding_cid = ANY($1) AND status <> 'released'
         ORDER BY holding_cid",
        cids,
    )
    .fetch_all(conn)
    .await?;
    Ok(rows)
}

/// The holdings reserved for `intent` now, each with its instrument, in the order they
/// were reserved.
pub async fn held_for(
    conn: &mut PgConnection,
    intent: IntentId,
) -> Result<Vec<(InstrumentId, Holding)>, StoreError> {
    let rows = sqlx::query!(
        r#"SELECT instrument_id, holding_cid, amount::text AS "amount!" FROM reservations
           WHERE intent_id = $1 AND status = 'reserved'
           ORDER BY id"#,
        intent.0,
    )
    .fetch_all(conn)
    .await?;
    rows.into_iter()
        .map(|row| {
            let holding = Holding {
                cid: row.holding_cid,
                amount: units::from_db(&row.amount)?,
            };
            Ok((InstrumentId(row.instrument_id), holding))
        })
        .collect()
}
