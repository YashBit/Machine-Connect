//! Budget holds: the two-phase budget entries (BUILD_README §2 "Budgets", §4).
//!
//! - [`hold`] is the only way to place a hold, and it always checks the budget's limits
//!   under a row lock on the budget. Two payments racing for the same budget therefore
//!   queue one behind the other and can't both fit (§4: "limits checked under a row
//!   lock"). The lock lasts until the caller's transaction ends, which is why `hold`
//!   takes a transaction.
//! - The rolling window is the last 24 hours by the database's clock (rule 8): open
//!   and posted holds count against the daily limit, voided ones don't.
//! - [`create`] gives an agent its budgets when it is registered, and [`of_agent`] shows
//!   them with what the rolling day has used.
//! - [`settle_holds`] posts an intent's holds when it executes, or voids them when it
//!   is dropped. Each hold is settled at most once.

use lg_core::{Amount, Reason};
use sqlx::{PgConnection, Postgres, Transaction};

use crate::ids::{AgentId, BudgetId, HoldId, InstrumentId, IntentId, OrganisationId};
use crate::instruments::decimals;
use crate::{StoreError, units};

/// A budget to give an agent in one instrument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewBudget {
    /// The agent's organisation.
    pub organisation: OrganisationId,
    /// The agent.
    pub agent: AgentId,
    /// The instrument: one budget each.
    pub instrument: InstrumentId,
    /// The most one payment may be, above zero.
    pub per_payment: Amount,
    /// The most in any 24 hours, fees included; at least `per_payment`.
    pub daily: Amount,
    /// The most one payment may pay in fees.
    pub max_fee: Amount,
    /// How far back the duplicate check looks, in seconds; 0 turns it off.
    pub duplicate_window_seconds: i32,
}

/// Gives an agent a budget. Run it inside the transaction that registers the agent.
pub async fn create(conn: &mut PgConnection, budget: &NewBudget) -> Result<BudgetId, StoreError> {
    let id = sqlx::query_scalar!(
        "INSERT INTO budgets (organisation_id, agent_id, instrument_id, per_payment_limit,
                              daily_limit, max_fee, duplicate_window_seconds)
         VALUES ($1, $2, $3, $4::text::numeric, $5::text::numeric, $6::text::numeric, $7)
         RETURNING id",
        budget.organisation.0,
        budget.agent.0,
        budget.instrument.0,
        units::to_db(budget.per_payment),
        units::to_db(budget.daily),
        units::to_db(budget.max_fee),
        budget.duplicate_window_seconds,
    )
    .fetch_one(conn)
    .await?;
    Ok(BudgetId(id))
}

/// An agent's budget, and how much of its rolling day is used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetUse {
    /// The instrument's symbol.
    pub symbol: String,
    /// The instrument's decimals.
    pub decimals: u8,
    /// The most one payment may be.
    pub per_payment: Amount,
    /// The most in any 24 hours.
    pub daily: Amount,
    /// The most one payment may pay in fees.
    pub max_fee: Amount,
    /// How far back the duplicate check looks, in seconds.
    pub duplicate_window_seconds: i32,
    /// What the last 24 hours hold: open and posted holds.
    pub used: Amount,
}

/// The agent's budgets with their use now, by symbol.
pub async fn of_agent(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    agent: AgentId,
) -> Result<Vec<BudgetUse>, StoreError> {
    let rows = sqlx::query!(
        r#"SELECT b.id, n.symbol, n.decimals, b.per_payment_limit::text AS "per_payment!",
                  b.daily_limit::text AS "daily!", b.max_fee::text AS "max_fee!",
                  b.duplicate_window_seconds
           FROM budgets b
           JOIN instruments n ON n.id = b.instrument_id
           WHERE b.organisation_id = $1 AND b.agent_id = $2
           ORDER BY n.symbol"#,
        organisation.0,
        agent.0,
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut budgets = Vec::with_capacity(rows.len());
    for row in rows {
        budgets.push(BudgetUse {
            symbol: row.symbol,
            decimals: decimals(row.decimals)?,
            per_payment: units::from_db(&row.per_payment)?,
            daily: units::from_db(&row.daily)?,
            max_fee: units::from_db(&row.max_fee)?,
            duplicate_window_seconds: row.duplicate_window_seconds,
            used: used_in_window(&mut *conn, BudgetId(row.id)).await?,
        });
    }
    Ok(budgets)
}

/// A hold to place for one intent on one budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewHold {
    /// The organisation the budget belongs to.
    pub organisation: OrganisationId,
    /// The agent the budget belongs to.
    pub agent: AgentId,
    /// The budget to hold against.
    pub budget: BudgetId,
    /// The intent the hold is for.
    pub intent: IntentId,
    /// The payment amount in this budget's instrument; checked against the per-payment
    /// limit. Zero when this budget only pays a fee.
    pub amount: Amount,
    /// The fee in this budget's instrument; checked against the maximum fee.
    pub fee: Amount,
}

/// What [`hold`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldOutcome {
    /// Held: `amount + fee` now counts against the daily limit.
    Held(HoldId),
    /// No such budget for this organisation and agent.
    NoBudget,
    /// The amount is above the per-payment limit.
    OverPaymentLimit,
    /// The fee is above the maximum fee.
    OverMaxFee,
    /// The last 24 hours' holds, plus this one, would pass the daily limit.
    OverDailyLimit {
        /// What the window already holds.
        used: Amount,
    },
}

impl HoldOutcome {
    /// The reason a refusal is recorded under (`decisions.reason`); `None` once held.
    pub fn refusal_reason(&self) -> Option<Reason> {
        match self {
            HoldOutcome::Held(_) => None,
            HoldOutcome::NoBudget => Some(Reason::NoBudget),
            HoldOutcome::OverPaymentLimit => Some(Reason::OverPaymentLimit),
            HoldOutcome::OverMaxFee => Some(Reason::OverMaxFee),
            HoldOutcome::OverDailyLimit { .. } => Some(Reason::OverDailyLimit),
        }
    }
}

/// How an intent's holds are settled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settlement {
    /// The intent executed: its holds stay counted.
    Post,
    /// The intent was dropped: its holds stop counting.
    Void,
}

impl Settlement {
    fn outcome(self) -> &'static str {
        match self {
            Settlement::Post => "posted",
            Settlement::Void => "voided",
        }
    }
}

/// Checks the budget's limits under a row lock and, if the payment fits, places the
/// hold. A refusal writes nothing.
pub async fn hold(
    tx: &mut Transaction<'_, Postgres>,
    hold: &NewHold,
) -> Result<HoldOutcome, StoreError> {
    let limits = sqlx::query!(
        r#"SELECT per_payment_limit::text AS "per_payment!",
                  daily_limit::text AS "daily!",
                  max_fee::text AS "max_fee!"
           FROM budgets
           WHERE id = $1 AND organisation_id = $2 AND agent_id = $3
           FOR UPDATE"#,
        hold.budget.0,
        hold.organisation.0,
        hold.agent.0,
    )
    .fetch_optional(&mut **tx)
    .await?;
    let Some(limits) = limits else {
        return Ok(HoldOutcome::NoBudget);
    };

    if hold.amount > units::from_db(&limits.per_payment)? {
        return Ok(HoldOutcome::OverPaymentLimit);
    }
    if hold.fee > units::from_db(&limits.max_fee)? {
        return Ok(HoldOutcome::OverMaxFee);
    }
    let total = hold
        .amount
        .checked_add(hold.fee)
        .map_err(|error| StoreError::Other(error.to_string()))?;
    let used = used_in_window(tx, hold.budget).await?;
    let fits = match used.checked_add(total) {
        Ok(after) => after <= units::from_db(&limits.daily)?,
        Err(_) => false,
    };
    if !fits {
        return Ok(HoldOutcome::OverDailyLimit { used });
    }

    let id = sqlx::query_scalar!(
        "INSERT INTO budget_holds (organisation_id, agent_id, budget_id, intent_id, amount)
         VALUES ($1, $2, $3, $4, $5::text::numeric)
         RETURNING id",
        hold.organisation.0,
        hold.agent.0,
        hold.budget.0,
        hold.intent.0,
        units::to_db(total),
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(HoldOutcome::Held(HoldId(id)))
}

/// What a budget's window holds now: its open and posted holds of the last 24 hours.
pub async fn used_in_window(
    conn: &mut PgConnection,
    budget: BudgetId,
) -> Result<Amount, StoreError> {
    let used = sqlx::query_scalar!(
        r#"SELECT COALESCE(SUM(h.amount), 0)::text AS "used!"
           FROM budget_holds h
           WHERE h.budget_id = $1
             AND h.created_at > now() - interval '24 hours'
             AND NOT EXISTS (
                 SELECT 1 FROM budget_settlements s
                 WHERE s.hold_id = h.id AND s.outcome = 'voided')"#,
        budget.0,
    )
    .fetch_one(conn)
    .await?;
    units::from_db(&used)
}

/// Posts or voids every hold of `intent` not settled yet. Returns how many it settled;
/// 0 means there was nothing left to settle.
pub async fn settle_holds(
    conn: &mut PgConnection,
    intent: IntentId,
    settlement: Settlement,
) -> Result<u64, StoreError> {
    let done = sqlx::query!(
        "INSERT INTO budget_settlements (hold_id, organisation_id, outcome)
         SELECT h.id, h.organisation_id, $2::text
         FROM budget_holds h
         WHERE h.intent_id = $1
           AND NOT EXISTS (SELECT 1 FROM budget_settlements s WHERE s.hold_id = h.id)",
        intent.0,
        settlement.outcome(),
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::HoldOutcome;
    use lg_core::Amount;

    /// The one list of reason codes (milestone 5).
    const REASONS: &str = include_str!("../../../spec/reasons.json");

    #[test]
    fn api_04_every_refusal_a_hold_gives_is_in_the_reasons_catalogue() {
        let catalogue: serde_json::Value = serde_json::from_str(REASONS).unwrap();
        let codes: Vec<&str> = catalogue["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|reason| reason["code"].as_str())
            .collect();
        let refusals = [
            HoldOutcome::NoBudget,
            HoldOutcome::OverPaymentLimit,
            HoldOutcome::OverMaxFee,
            HoldOutcome::OverDailyLimit { used: Amount::ZERO },
        ];
        for outcome in refusals {
            // A new outcome breaks this match, so it can't skip the catalogue.
            match outcome {
                HoldOutcome::Held(_)
                | HoldOutcome::NoBudget
                | HoldOutcome::OverPaymentLimit
                | HoldOutcome::OverMaxFee
                | HoldOutcome::OverDailyLimit { .. } => {}
            }
            let reason = outcome.refusal_reason().unwrap().code();
            assert!(
                codes.contains(&reason),
                "{reason} is not in spec/reasons.json"
            );
        }
    }
}
