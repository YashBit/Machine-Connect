//! Sending admitted payments and settling them (milestone 9; BUILD_README §3.4 A3 and A4,
//! ADR 0010).
//!
//! **Sending** ([`Payments::send_for`]), one organisation at a time:
//!
//! 1. What is waiting is read first, then the ledger: its position, the account's
//!    delegations and its holdings. Only payments that were waiting before that read are
//!    sent, so whatever they rely on was on the ledger when we looked.
//! 2. One transaction, under the delegations' locks: the preflight drops what can't
//!    execute any more and picks a batch; every payment's reserved holdings are checked
//!    and the ones that are gone replaced; the batch is recorded with the write-ahead and
//!    its payments become `draining`.
//! 3. The batch is submitted, with no transaction open (rule 2).
//! 4. One transaction records how it ended:
//!    - **Committed**: payments `executed`, budget holds posted, holdings consumed, the
//!      delegation's nonce moved on.
//!    - **Definitely refused**: nothing executed. The payments go back to wait, and the
//!      next batch is smaller: one agent alone, then part of its chain, then one payment.
//!      Only a payment that fails on its own is dropped.
//!    - **Unknown**: nothing is recorded. The money may have moved.
//!
//! **Settling** ([`Payments::settle_batch`]) finishes the unknown ones and those whose
//! sender died: the ledger's record of the command decides. If it has none after longer
//! than a command can still be on its way, the delegation's nonce does: passed, the batch
//! executed; not passed, it never will, and the payments go back to wait.
//!
//! **A payment can't execute twice**: it signs one nonce, the ledger runs each of a
//! delegation's nonces once, and a batch is all or nothing. So sending again is always
//! safe; what these rules protect is telling an agent that a payment failed when it
//! didn't, which would make it pay again.
//!
//! Each step may be cut off anywhere: before step 2 commits nothing happened; after it,
//! settling finishes the batch.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use lg_core::canton_v3::{
    AgentSignature, ExpiryMicros, Instrument, InstrumentId as LedgerInstrumentId, Memo, Nonce,
    PartyId, PaymentFields, RegistrationId, SignedFee, SignedFees,
};
use lg_core::{Decimals, PositiveAmount, Reason};
use lg_rail::{
    Batch, BatchId, Committed, ContractRef, Delegation, Holding, IntentRef, LedgerError,
    LedgerPosition, Leg, MAX_LEGS, Outcome, Rail, RejectionKind, SignedPayment,
};
use lg_store::agents::{self, AgentStatus};
use lg_store::budgets::{self, Settlement};
use lg_store::drains::{self, DrainingIntent, WaitingAccount, WaitingIntent};
use lg_store::ids::{DelegationId, IntentId, OrganisationId, SubmissionId};
use lg_store::intents;
use lg_store::lease::Lease;
use lg_store::reservations::{self, ReservationEnd};
use lg_store::submissions::{self, Advanced, InFlight, Start, Step};
use lg_store::{PgConnection, PgPool, StoreError};

use crate::admission::checks::MIN_TIME_LEFT_MICROS;
use crate::chore::{Chore, Progress};
use crate::funds::{self, Cover, Free};

/// A batch of payments, as `submissions.kind`.
pub const DRAIN: &str = "drain";
/// How many accounts one pass sends for, and how many batches one pass settles.
const PER_PASS: i64 = 20;
/// A payment refused on its own this many times is dropped (`too_many_attempts`).
const MAX_ATTEMPTS: i32 = 10;
/// A chain that failed twice is sent this many payments at a time.
const SHORT_PREFIX: usize = 7;

/// How long things may take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// How long a sender holds its batch: longer than a submission may wait for its
    /// outcome, so no one settles what is still being sent.
    pub lease: Duration,
    /// How soon to look again at a batch whose outcome isn't known.
    pub recheck: Duration,
    /// How long after a batch was made the ledger can still have it on the way: past it,
    /// a command the ledger has no record of never ran.
    pub give_up_after: Duration,
    /// This process's name, as a lease owner: 1 to 128 bytes.
    pub instance: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            lease: Duration::from_secs(150),
            recheck: Duration::from_secs(5),
            give_up_after: Duration::from_secs(300),
            instance: "lg-worker".to_owned(),
        }
    }
}

/// What went wrong with one account's or one batch's turn. Everything it was about is
/// kept, and comes due again.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Trouble {
    /// Our own database.
    #[error("database: {0}")]
    Store(#[from] StoreError),
    /// The ledger.
    #[error("ledger: {0}")]
    Ledger(#[from] LedgerError),
    /// Something that shouldn't be, for a person to look at.
    #[error("{0}")]
    Broken(String),
}

impl From<lg_store::SqlxError> for Trouble {
    fn from(error: lg_store::SqlxError) -> Self {
        Trouble::Store(error.into())
    }
}

/// How a turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    /// Something moved on: a batch settled, or payments were dropped.
    Moved,
    /// Nothing to do now.
    Idle,
}

/// The money path after admission, over the database and a rail.
pub struct Payments<R> {
    pool: PgPool,
    rail: R,
    settings: Settings,
}

/// A batch ready to submit.
struct Ready {
    id: SubmissionId,
    batch: Batch,
}

/// What the preflight decided about one account's waiting payments.
#[derive(Debug, Default, PartialEq, Eq)]
struct Plan {
    /// Payments that can't execute any more, each with why.
    dropped: Vec<(IntentId, Reason)>,
    /// Chains that can be sent now, each in nonce order.
    chains: Vec<Vec<usize>>,
    /// Payments that need a person.
    broken: Vec<IntentId>,
}

impl<R: Rail> Payments<R> {
    /// The money path over `pool` and `rail`.
    pub fn new(pool: PgPool, rail: R, settings: Settings) -> Self {
        Payments {
            pool,
            rail,
            settings,
        }
    }

    /// Sends one batch for each account that has payments waiting.
    pub async fn send_due(&self) -> Result<Progress, StoreError> {
        let mut conn = self.pool.acquire().await?;
        let accounts = drains::waiting_accounts(&mut conn, PER_PASS).await?;
        drop(conn);
        let mut progress = Progress::default();
        for account in accounts {
            progress.note(&account.account, self.send_for(&account).await);
        }
        Ok(progress)
    }

    /// Settles batches whose outcome isn't recorded and that no one holds.
    pub async fn settle_due(&self) -> Result<Progress, StoreError> {
        let mut conn = self.pool.acquire().await?;
        let batches = submissions::take_in_flight(&mut conn, DRAIN, self.lease(), PER_PASS).await?;
        drop(conn);
        let mut progress = Progress::default();
        for batch in batches {
            progress.note(&batch.id.0.to_string(), self.settle_batch(&batch).await);
        }
        Ok(progress)
    }

    /// Sends one batch of the account's waiting payments, and records how it ended.
    pub async fn send_for(&self, account: &WaitingAccount) -> Result<Turn, Trouble> {
        let mut conn = self.pool.acquire().await?;
        let waiting = drains::waiting_intents(&mut conn, account.organisation).await?;
        let instruments = drains::waiting_instruments(&mut conn, account.organisation)
            .await?
            .iter()
            .map(ledger_instrument)
            .collect::<Result<Vec<_>, _>>()?;
        drop(conn);

        let position = self.rail.position().await?;
        let delegations = self.rail.delegations(&account.account).await?;
        let holdings = self.rail.holdings(&account.account, &instruments).await?;

        let (ready, dropped) = self
            .take_batch(account, &waiting, position, &delegations, holdings)
            .await?;
        let Some(ready) = ready else {
            return Ok(if dropped { Turn::Moved } else { Turn::Idle });
        };
        let outcome = self.rail.submit(&ready.batch).await;
        self.record(account.organisation, ready.id, outcome).await?;
        Ok(Turn::Moved)
    }

    /// Step 2. Answers with the batch, if there is one to send, and whether payments were
    /// dropped.
    async fn take_batch(
        &self,
        account: &WaitingAccount,
        known: &HashSet<IntentId>,
        position: LedgerPosition,
        delegations: &[Delegation],
        holdings: Vec<Holding>,
    ) -> Result<(Option<Ready>, bool), Trouble> {
        let on_ledger = newest(delegations);
        let live: HashMap<String, Holding> = holdings
            .iter()
            .map(|holding| (holding.contract.as_str().to_owned(), holding.clone()))
            .collect();

        let mut tx = self.pool.begin().await?;
        let waiting = drains::lock_waiting(&mut tx, account.organisation).await?;
        let plan = preflight(&waiting.intents, waiting.now_micros, known, &on_ledger);
        let mut dropped = plan.dropped;
        let picked = pick(&waiting.intents, &plan.chains);

        let mut free = Free::of(&mut tx, holdings).await?;
        let mut legs = Vec::with_capacity(picked.len());
        let mut sent = Vec::with_capacity(picked.len());
        let mut broken_chains: HashSet<DelegationId> = HashSet::new();
        for intent in picked.into_iter().map(|index| &waiting.intents[index]) {
            if broken_chains.contains(&intent.delegation) {
                continue;
            }
            let delegation = on_ledger
                .get(intent.registration_id.as_str())
                .ok_or_else(|| Trouble::Broken("a picked payment lost its delegation".into()))?;
            let fields = payment_fields(&account.account, intent)?;
            let needs = funds::needs(
                std::iter::once((
                    intent.instrument.id,
                    fields.instrument.clone(),
                    intent.amount,
                ))
                .chain(
                    intent.fees.iter().zip(fields.fees.as_slice()).map(
                        |((listed, amount), fee)| (listed.id, fee.instrument.clone(), *amount),
                    ),
                ),
            )?;
            let covered = funds::cover(
                &mut tx,
                account.organisation,
                intent.id,
                &needs,
                &live,
                &mut free,
            )
            .await?;
            match covered {
                Cover::Full(inputs) => {
                    legs.push(leg(intent, delegation.contract.clone(), fields, inputs)?);
                    sent.push(intent);
                }
                Cover::Short => {
                    // The organisation spent what was set aside. The agent's later
                    // payments can't execute without this one.
                    broken_chains.insert(intent.delegation);
                    dropped.push((intent.id, Reason::InsufficientFunds));
                    dropped.extend(followers(&waiting.intents, intent));
                }
            }
        }
        for (intent, reason) in &dropped {
            drop_payment(&mut tx, *intent, *reason).await?;
        }
        for (delegation, registration) in chains_seen(&waiting.intents) {
            if let Some(seen) = on_ledger.get(registration) {
                let nonce = signed(seen.nonce)?;
                agents::observe_delegation(&mut tx, delegation, seen.contract.as_str(), nonce)
                    .await?;
            }
        }
        if legs.is_empty() {
            tx.commit().await?;
            if let Some(intent) = plan.broken.first() {
                return Err(Trouble::Broken(format!(
                    "payment {} was sent before and the ledger has passed its nonce, but no \
                     batch of it is recorded as executed: it is left as it is",
                    intent.0
                )));
            }
            return Ok((None, !dropped.is_empty()));
        }

        // The write-ahead: the batch, its position and its payments, before anything is
        // sent.
        let id = submissions::create(
            &mut tx,
            account.organisation,
            DRAIN,
            Start::Drain {
                offset_lower_bound: signed(position.0)?,
                lease: self.lease(),
            },
            None,
        )
        .await?;
        let ids: Vec<IntentId> = sent.iter().map(|intent| intent.id).collect();
        let taken = intents::take_into_batch(&mut tx, id, &ids).await?;
        if usize::try_from(taken).ok() != Some(ids.len()) {
            return Err(Trouble::Broken(
                "a waiting payment moved while its delegation was locked".into(),
            ));
        }
        let batch = BatchId::new(id.0.to_string())
            .and_then(|batch| Batch::new(batch, legs))
            .map_err(|error| Trouble::Broken(format!("a batch we made: {error}")))?;
        tx.commit().await?;
        Ok((Some(Ready { id, batch }), !dropped.is_empty()))
    }

    /// Step 4.
    async fn record(
        &self,
        organisation: OrganisationId,
        id: SubmissionId,
        outcome: Result<Committed, LedgerError>,
    ) -> Result<(), Trouble> {
        match outcome {
            Ok(committed) => self.executed(organisation, id, Some(&committed)).await,
            Err(error) if error.nothing_happened() => {
                self.refused(organisation, id, &error).await?;
                Err(error.into())
            }
            Err(error) => {
                self.look_again_soon(organisation, id).await?;
                Err(error.into())
            }
        }
    }

    /// Settles one batch we hold the lease on: the ledger's record of it decides, then the
    /// delegations' nonces.
    pub async fn settle_batch(&self, batch: &InFlight) -> Result<Turn, Trouble> {
        let mut conn = self.pool.acquire().await?;
        let payments = drains::draining(&mut conn, batch.id).await?;
        drop(conn);
        let Some(first) = payments.first() else {
            return Err(Trouble::Broken(format!(
                "batch {} is in flight without payments",
                batch.id.0
            )));
        };
        let since = LedgerPosition(u64::try_from(batch.offset_lower_bound).unwrap_or(0));
        let command = batch.id.0.to_string();
        match self.rail.outcome(&command, &first.account, since).await {
            Ok(Outcome::Committed(committed)) => {
                self.executed(batch.organisation, batch.id, Some(&committed))
                    .await?;
                Ok(Turn::Moved)
            }
            Ok(Outcome::Rejected(error)) => {
                self.refused(batch.organisation, batch.id, &error).await?;
                Ok(Turn::Moved)
            }
            Ok(Outcome::Unseen)
                if u64::try_from(batch.age_seconds).unwrap_or(0)
                    < self.settings.give_up_after.as_secs() =>
            {
                self.look_again_soon(batch.organisation, batch.id).await?;
                Ok(Turn::Idle)
            }
            Ok(Outcome::Unseen) => {
                let delegations = self.rail.delegations(&first.account).await?;
                let on_ledger = newest(&delegations);
                let passed = payments.iter().any(|payment| {
                    on_ledger
                        .get(payment.registration_id.as_str())
                        .is_some_and(|now| signed(now.nonce).is_ok_and(|n| n > payment.nonce))
                });
                if passed {
                    // A batch is all or nothing, so one executed payment means all did.
                    self.executed(batch.organisation, batch.id, None).await?;
                } else {
                    self.never_ran(batch.organisation, batch.id).await?;
                }
                Ok(Turn::Moved)
            }
            Err(error) => {
                self.look_again_soon(batch.organisation, batch.id).await?;
                Err(error.into())
            }
        }
    }

    /// The batch executed: every payment `executed`, its holds posted and its holdings
    /// consumed, and its delegation's nonce moved on, in one transaction (D90).
    /// `committed` is `None` when only the nonces told us.
    async fn executed(
        &self,
        organisation: OrganisationId,
        id: SubmissionId,
        committed: Option<&Committed>,
    ) -> Result<(), Trouble> {
        let mut tx = self.pool.begin().await?;
        let payments = lock_batch(&mut tx, id).await?;
        let step = match committed {
            Some(committed) => Step::Confirmed {
                update_id: &committed.update_id,
                completion_offset: committed
                    .position
                    .and_then(|position| i64::try_from(position.0).ok()),
            },
            None => Step::Observed,
        };
        match submissions::advance(&mut tx, organisation, id, step, None).await? {
            Advanced::Moved => {}
            Advanced::Elsewhere(submissions::Status::Confirmed) => return Ok(()),
            other => {
                return Err(Trouble::Broken(format!(
                    "batch {} executed on the ledger, but is recorded as {other:?}",
                    id.0
                )));
            }
        }
        let ids: Vec<IntentId> = payments.iter().map(|payment| payment.id).collect();
        intents::mark_executed(&mut tx, id, &ids).await?;
        for payment in &payments {
            budgets::settle_holds(&mut tx, payment.id, Settlement::Post).await?;
            reservations::settle(&mut tx, payment.id, ReservationEnd::Consumed).await?;
            agents::advance_nonce(&mut tx, payment.delegation, payment.nonce + 1).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// The ledger refused the batch: nothing executed. A payment alone in it that broke a
    /// ledger rule, or was refused too often, is dropped with the agent's later ones;
    /// anything else goes back to wait.
    async fn refused(
        &self,
        organisation: OrganisationId,
        id: SubmissionId,
        error: &LedgerError,
    ) -> Result<(), Trouble> {
        let kind = error.rejection_kind();
        // A busy ledger, or our own credentials, say nothing about the payments.
        let counted = !matches!(
            kind,
            Some(RejectionKind::Busy | RejectionKind::Unauthorized)
        );
        let detail = serde_json::json!({ "failure": error.detail() }).to_string();
        let mut tx = self.pool.begin().await?;
        let payments = lock_batch(&mut tx, id).await?;
        if submissions::advance(&mut tx, organisation, id, Step::Failed, Some(&detail)).await?
            != Advanced::Moved
        {
            return Ok(());
        }
        let fatal = match (payments.as_slice(), kind) {
            ([alone], Some(RejectionKind::LedgerRule | RejectionKind::InvalidRequest)) => {
                Some((alone, Reason::RejectedByLedger))
            }
            ([alone], _) if counted && alone.attempts + 1 >= MAX_ATTEMPTS => {
                Some((alone, Reason::TooManyAttempts))
            }
            _ => None,
        };
        match fatal {
            Some((payment, reason)) => {
                drop_payment(&mut tx, payment.id, reason).await?;
                for later in
                    drains::pending_after(&mut tx, payment.delegation, payment.nonce).await?
                {
                    drop_payment(&mut tx, later, Reason::EarlierPaymentFailed).await?;
                }
            }
            None => {
                intents::requeue_batch(&mut tx, id, counted).await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }

    /// The ledger never saw the batch, and it is too late for it to arrive.
    async fn never_ran(
        &self,
        organisation: OrganisationId,
        id: SubmissionId,
    ) -> Result<(), Trouble> {
        let mut tx = self.pool.begin().await?;
        lock_batch(&mut tx, id).await?;
        let detail = r#"{"failure": "the ledger never saw it"}"#;
        if submissions::advance(&mut tx, organisation, id, Step::Failed, Some(detail)).await?
            == Advanced::Moved
        {
            intents::requeue_batch(&mut tx, id, true).await?;
            tx.commit().await?;
        }
        Ok(())
    }

    /// Lets the batch come due again soon, instead of when the sender's lease runs out.
    async fn look_again_soon(
        &self,
        organisation: OrganisationId,
        id: SubmissionId,
    ) -> Result<(), Trouble> {
        let soon = Lease {
            owner: &self.settings.instance,
            ttl: self.settings.recheck,
        };
        let mut conn = self.pool.acquire().await?;
        submissions::renew_lease(&mut conn, organisation, id, soon).await?;
        Ok(())
    }

    fn lease(&self) -> Lease<'_> {
        Lease {
            owner: &self.settings.instance,
            ttl: self.settings.lease,
        }
    }
}

/// Sends what is waiting (A3).
pub struct SendDue<R>(pub Arc<Payments<R>>);

impl<R: Rail + 'static> Chore for SendDue<R> {
    fn name(&self) -> &'static str {
        "send-payments"
    }

    async fn run(&self) -> Result<Progress, String> {
        self.0.send_due().await.map_err(|error| error.to_string())
    }
}

/// Settles what was sent and not recorded (A4).
pub struct SettleDue<R>(pub Arc<Payments<R>>);

impl<R: Rail + 'static> Chore for SettleDue<R> {
    fn name(&self) -> &'static str {
        "settle-payments"
    }

    async fn run(&self) -> Result<Progress, String> {
        self.0.settle_due().await.map_err(|error| error.to_string())
    }
}

/// A3.3: what becomes of each waiting payment, delegation by delegation, in nonce order.
///
/// - The agent was revoked, or the ledger has no such delegation any more: all of its
///   payments are dropped.
/// - A payment too close to its expiry is dropped, and the agent's later ones with it:
///   they sign nonces the ledger will never reach.
/// - A nonce the ledger has passed is dropped if we never sent it. If we did, it may have
///   executed: it is left for a person, never called failed.
/// - A nonce ahead of the ledger's waits.
fn preflight(
    waiting: &[WaitingIntent],
    now_micros: i64,
    known: &HashSet<IntentId>,
    on_ledger: &HashMap<&str, &Delegation>,
) -> Plan {
    let mut plan = Plan::default();
    let mut start = 0;
    while start < waiting.len() {
        let end = waiting[start..]
            .iter()
            .position(|intent| intent.delegation != waiting[start].delegation)
            .map_or(waiting.len(), |offset| start + offset);
        let chain = &waiting[start..end];
        let first = &chain[0];
        let delegation = on_ledger.get(first.registration_id.as_str());
        // A payment that came after we read the ledger says nothing about what we read.
        let gone = delegation.is_none() && known.contains(&first.id);
        if first.agent_status == AgentStatus::Revoked || gone {
            plan.dropped
                .extend(chain.iter().map(|i| (i.id, Reason::AgentRevoked)));
            start = end;
            continue;
        }
        let Some(delegation) = delegation else {
            start = end;
            continue;
        };
        let mut next = delegation.nonce;
        let mut sendable = Vec::new();
        for (offset, intent) in chain.iter().enumerate() {
            let nonce = u64::try_from(intent.nonce).unwrap_or(0);
            if nonce < next {
                if intent.attempts > 0 {
                    plan.broken.push(intent.id);
                } else {
                    plan.dropped.push((intent.id, Reason::RejectedByLedger));
                }
                continue;
            }
            if intent.expiry_micros < now_micros.saturating_add(MIN_TIME_LEFT_MICROS) {
                plan.dropped.push((intent.id, Reason::Expired));
                plan.dropped.extend(
                    chain[offset + 1..]
                        .iter()
                        .map(|later| (later.id, Reason::EarlierPaymentFailed)),
                );
                break;
            }
            if nonce > next || !known.contains(&intent.id) {
                break;
            }
            sendable.push(start + offset);
            next += 1;
        }
        if !sendable.is_empty() {
            plan.chains.push(sendable);
        }
        start = end;
    }
    plan
}

/// Which payments go in this batch. The chain that has waited longest decides: if a batch
/// of it was refused before, it goes alone, and less of it each time, until the payment
/// at fault is alone (A3.5). Otherwise every chain with a clean record goes with it, up
/// to [`MAX_LEGS`] payments.
fn pick(waiting: &[WaitingIntent], chains: &[Vec<usize>]) -> Vec<usize> {
    let attempts = |chain: &Vec<usize>| {
        chain
            .iter()
            .map(|&index| waiting[index].attempts)
            .max()
            .unwrap_or(0)
    };
    // Ids are made in time order.
    let Some(oldest) = chains
        .iter()
        .filter(|chain| !chain.is_empty())
        .min_by_key(|chain| waiting[chain[0]].id)
    else {
        return Vec::new();
    };
    let alone = |most: usize| oldest.iter().copied().take(most).collect();
    match attempts(oldest) {
        0 => chains
            .iter()
            .filter(|chain| attempts(chain) == 0)
            .flatten()
            .copied()
            .take(MAX_LEGS)
            .collect(),
        1 => alone(MAX_LEGS),
        2 => alone(SHORT_PREFIX),
        _ => alone(1),
    }
}

/// The agent's payments after `intent`, which can't execute without it.
fn followers(waiting: &[WaitingIntent], intent: &WaitingIntent) -> Vec<(IntentId, Reason)> {
    waiting
        .iter()
        .filter(|later| later.delegation == intent.delegation && later.nonce > intent.nonce)
        .map(|later| (later.id, Reason::EarlierPaymentFailed))
        .collect()
}

/// Each delegation among the waiting payments, once, with its registration.
fn chains_seen(waiting: &[WaitingIntent]) -> HashMap<DelegationId, &str> {
    waiting
        .iter()
        .map(|intent| (intent.delegation, intent.registration_id.as_str()))
        .collect()
}

/// The ledger's delegations by registration id.
fn newest(delegations: &[Delegation]) -> HashMap<&str, &Delegation> {
    let mut newest: HashMap<&str, &Delegation> = HashMap::new();
    for delegation in delegations {
        let seen = newest
            .entry(delegation.registration_id.as_str())
            .or_insert(delegation);
        if delegation.nonce > seen.nonce {
            *seen = delegation;
        }
    }
    newest
}

/// Drops one payment: its holds stop counting and its holdings are free again.
async fn drop_payment(
    conn: &mut PgConnection,
    intent: IntentId,
    reason: Reason,
) -> Result<(), StoreError> {
    if intents::drop_intents(conn, &[intent], reason.code()).await? == 1 {
        budgets::settle_holds(conn, intent, Settlement::Void).await?;
        reservations::settle(conn, intent, ReservationEnd::Released).await?;
    }
    Ok(())
}

/// The batch's payments still draining, with their delegations locked: the same order of
/// locks as admission and sending, delegations first.
async fn lock_batch(
    conn: &mut PgConnection,
    id: SubmissionId,
) -> Result<Vec<DrainingIntent>, StoreError> {
    let payments = drains::draining(conn, id).await?;
    let delegations: Vec<DelegationId> = payments
        .iter()
        .map(|payment| payment.delegation)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    drains::lock_delegations(conn, &delegations).await?;
    Ok(payments)
}

/// One payment as the rail takes it: exactly what the agent signed.
fn leg(
    intent: &WaitingIntent,
    delegation: ContractRef,
    fields: PaymentFields,
    inputs: Vec<Holding>,
) -> Result<Leg, Trouble> {
    let signature =
        AgentSignature::from_der_hex(&hex::encode(&intent.signature)).map_err(stored)?;
    Ok(Leg {
        intent: IntentRef::new(intent.id.0.to_string()).map_err(stored)?,
        delegation,
        payment: SignedPayment::CantonV3 { fields, signature },
        inputs,
    })
}

/// The signed fields, back from the rows admission checked and stored them in.
fn payment_fields(account: &str, intent: &WaitingIntent) -> Result<PaymentFields, Trouble> {
    let fees = intent
        .fees
        .iter()
        .map(|(instrument, amount)| {
            Ok(SignedFee {
                instrument: ledger_instrument(instrument)?,
                amount: *amount,
            })
        })
        .collect::<Result<Vec<_>, Trouble>>()?;
    Ok(PaymentFields {
        sender: PartyId::new(account).map_err(stored)?,
        provider: PartyId::new(intent.provider.as_str()).map_err(stored)?,
        registration_id: RegistrationId::new(intent.registration_id.as_str()).map_err(stored)?,
        receiver: PartyId::new(intent.receiver.as_str()).map_err(stored)?,
        amount: PositiveAmount::new(intent.amount).map_err(stored)?,
        instrument: ledger_instrument(&intent.instrument)?,
        fees: SignedFees::new(fees).map_err(stored)?,
        nonce: Nonce::new(u64::try_from(intent.nonce).map_err(stored)?).map_err(stored)?,
        expiry: ExpiryMicros::new(intent.expiry_micros).map_err(stored)?,
        memo: Memo::new(intent.memo.as_str()).map_err(stored)?,
    })
}

/// A listed instrument, as the ledger names it.
fn ledger_instrument(listed: &lg_store::instruments::Instrument) -> Result<Instrument, Trouble> {
    Instrument::new(
        PartyId::new(listed.admin.as_str()).map_err(stored)?,
        LedgerInstrumentId::new(listed.ledger_id.as_str()).map_err(stored)?,
        Decimals::new(listed.decimals).map_err(stored)?,
    )
    .map_err(stored)
}

/// A nonce or position as the database holds it.
fn signed(value: u64) -> Result<i64, Trouble> {
    i64::try_from(value).map_err(|_| Trouble::Broken(format!("{value} is out of range")))
}

/// Something we stored that doesn't read back.
fn stored(error: impl std::fmt::Display) -> Trouble {
    Trouble::Broken(format!("a stored payment doesn't read back: {error}"))
}

impl Progress {
    /// Counts one turn.
    fn note(&mut self, what: &str, turn: Result<Turn, Trouble>) {
        match turn {
            Ok(Turn::Moved) => self.done += 1,
            Ok(Turn::Idle) => {}
            Err(error) => self.trouble = Some(format!("{what}: {error}")),
        }
    }
}
