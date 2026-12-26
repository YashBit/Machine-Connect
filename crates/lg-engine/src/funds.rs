//! Which holdings pay for a payment (D38; ADR 0010). A Canton account holds its money as
//! separate contracts; a payment spends whole ones and the ledger gives back the change.
//! Admission reserves enough of them for the amount and the fees, and the drain replaces
//! the ones the ledger no longer has. Both choose the same way: the account's holdings
//! that nothing else has reserved, largest first, so a payment spends as few as it can.

use std::collections::{HashMap, HashSet};

use lg_core::Amount;
use lg_core::canton_v3::Instrument;
use lg_rail::Holding;
use lg_store::ids::{InstrumentId, IntentId, OrganisationId};
use lg_store::reservations::{self, Reserved};
use lg_store::{PgConnection, Postgres, StoreError, Transaction};

/// What a payment spends in one instrument: its amount, its fee, or both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Need {
    pub id: InstrumentId,
    pub instrument: Instrument,
    pub amount: Amount,
}

/// Adds up a payment's amount and fees by instrument, leaving out what is zero. Sorted by
/// id, so two payments lock their holdings in the same order.
pub(crate) fn needs(
    parts: impl IntoIterator<Item = (InstrumentId, Instrument, Amount)>,
) -> Result<Vec<Need>, StoreError> {
    let mut needs: Vec<Need> = Vec::new();
    for (id, instrument, amount) in parts {
        if amount.is_zero() {
            continue;
        }
        match needs.iter_mut().find(|need| need.id == id) {
            Some(need) => {
                need.amount = need
                    .amount
                    .checked_add(amount)
                    .map_err(|error| StoreError::Other(error.to_string()))?;
            }
            None => needs.push(Need {
                id,
                instrument,
                amount,
            }),
        }
    }
    needs.sort_by_key(|need| need.id);
    Ok(needs)
}

/// The account's holdings that no payment has reserved.
pub(crate) struct Free(Vec<Holding>);

impl Free {
    /// Of `holdings`, as just read from the ledger, the ones not reserved, consumed or
    /// replaced in our own books: largest first, then by contract id.
    pub(crate) async fn of(
        conn: &mut PgConnection,
        mut holdings: Vec<Holding>,
    ) -> Result<Self, StoreError> {
        let cids: Vec<String> = holdings
            .iter()
            .map(|holding| holding.contract.as_str().to_owned())
            .collect();
        let blocked: HashSet<String> = reservations::blocked(conn, &cids)
            .await?
            .into_iter()
            .collect();
        holdings.retain(|holding| !blocked.contains(holding.contract.as_str()));
        holdings.sort_by(|a, b| {
            b.amount
                .cmp(&a.amount)
                .then_with(|| a.contract.cmp(&b.contract))
        });
        Ok(Free(holdings))
    }

    /// The largest free holding of `instrument`, taken out of the free ones.
    fn take(&mut self, instrument: &Instrument) -> Option<Holding> {
        let at = self
            .0
            .iter()
            .position(|holding| holding.instrument == *instrument)?;
        Some(self.0.remove(at))
    }
}

/// What one payment spends: its live holdings, by contract id.
pub(crate) enum Cover {
    /// These cover it, and they are reserved for it.
    Full(Vec<Holding>),
    /// The free holdings don't cover it. What was reserved on the way stays reserved
    /// until the caller rolls back or settles the payment.
    Short,
}

/// Makes the payment's reservations cover `needs`: keeps the ones the ledger still has
/// (`live`), replaces the ones it doesn't, and reserves more while they fall short. A
/// holding another payment takes at the same moment is skipped.
pub(crate) async fn cover(
    tx: &mut Transaction<'_, Postgres>,
    organisation: OrganisationId,
    intent: IntentId,
    needs: &[Need],
    live: &HashMap<String, Holding>,
    free: &mut Free,
) -> Result<Cover, StoreError> {
    let held = reservations::held_for(tx, intent).await?;
    let mut inputs = Vec::new();
    for need in needs {
        let mut covered = Amount::ZERO;
        let mut gone = Vec::new();
        for (_, holding) in held.iter().filter(|(id, _)| *id == need.id) {
            match live.get(&holding.cid) {
                Some(holding) => {
                    covered = add(covered, holding.amount)?;
                    inputs.push(holding.clone());
                }
                None => gone.push(holding.cid.as_str()),
            }
        }
        while covered < need.amount {
            let Some(holding) = free.take(&need.instrument) else {
                return Ok(Cover::Short);
            };
            let row = reservations::Holding {
                cid: holding.contract.as_str().to_owned(),
                amount: holding.amount,
            };
            let reserved = match gone.last() {
                Some(old) => reservations::replace(tx, old, &row).await?,
                None => reservations::reserve(tx, organisation, intent, need.id, &[row]).await?,
            };
            if reserved == Reserved::Done {
                gone.pop();
                covered = add(covered, holding.amount)?;
                inputs.push(holding);
            }
        }
    }
    Ok(Cover::Full(inputs))
}

fn add(a: Amount, b: Amount) -> Result<Amount, StoreError> {
    a.checked_add(b)
        .map_err(|error| StoreError::Other(error.to_string()))
}
