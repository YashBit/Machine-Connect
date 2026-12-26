//! `submit_payment`: admission of one signed payment (BUILD_README §3.4 A2; ADR 0008,
//! D86–D96).
//!
//! 1. **Authenticate, writing nothing (D86).** Find the delegation by rail and
//!    registration id, read the signed fields with the decimals of instruments we list,
//!    and verify the signature with the delegation's key. Until that passes, a failure
//!    is answered but never recorded.
//! 2. **Lock the delegation (D89).** One transaction; the delegation's row lock makes
//!    this agent's payments on this rail go one at a time.
//! 3. **A repeat (D87).** The same payment id with the same signature gets the first
//!    answer, as the payment stands now; with another signature, `invalid_request`.
//! 4. **The checks (D88 steps 3–12)**, as the pure function in [`super::checks`].
//! 5. **The intent and its budget holds (step 13)**, budgets locked in id order (D89). A
//!    limit refuses the whole payment: the transaction is rolled back and the refusal is
//!    recorded on its own.
//! 6. **The holdings (step 14)**: enough of the organisation's holdings for the amount and
//!    the fees are reserved for the payment (D38), or it is refused, `insufficient_funds`.
//! 7. **The decision**, in the same transaction as the intent. Commit.
//!
//! No network call happens inside the transaction (rule 2): what the organisation holds is
//! read from the ledger before it opens. If that read fails nothing is admitted and
//! nothing is recorded. `payment_status`, the fee quote and the `AgentApi` implementation
//! are in [`super::status`].

use lg_core::canton_v3::{
    AgentPublicKey, AgentSignature, CantonV3, ExpiryMicros, Instrument,
    InstrumentId as LedgerInstrumentId, Memo, Nonce, PartyId, PaymentFields, RegistrationId,
    SignedFee, SignedFees,
};
use lg_core::{Amount, Decimals, PaymentStatus, PositiveAmount, Reason, SigningScheme};
use lg_rail::{Holding, Rail};
use lg_store::admission::{self as reads, AgentBudget, Delegation, Locked};
use lg_store::budgets::{self, NewHold};
use lg_store::decisions::{self, NewDecision, Outcome, PaymentRecord};
use lg_store::ids::{BudgetId, InstrumentId, IntentId, ReceiverId};
use lg_store::intents::{self, Inserted, NewIntent};
use lg_store::{PgConnection, PgPool, Postgres, StoreError, Transaction};

use super::checks::{
    self, AccountStatus, AgentStatus, DelegationStatus, Fee, Signed, Snapshot, Verdict,
};
use crate::agent_api::{EngineError, FeeLeg, PaymentAnswer, PaymentDetails, SubmittedPayment};
use crate::funds::{self, Cover, Free, Need};

/// The one rail in v0.1.
pub(super) const CANTON: &str = "canton";

/// Admission over the database and a rail's holdings, with the fee quote from settings
/// (D93).
pub struct Admission<R> {
    pub(super) pool: PgPool,
    pub(super) rail: R,
    pub(super) quote: Vec<FeeLeg>,
}

/// A signed payment read and authenticated (D86).
struct Authenticated {
    delegation: Delegation,
    fields: PaymentFields,
    /// The payment's instrument.
    instrument: InstrumentId,
    /// The signed fees, in signed order.
    fees: Vec<Fee>,
    /// What the amount and the fees spend, by instrument.
    needs: Vec<Need>,
    /// The signature, as hex of its DER form.
    signature_hex: String,
}

/// Why admission stopped before it could record anything (D86).
enum Stop {
    /// Answer `refused` with this reason. Nothing is recorded.
    Refuse(Reason),
    /// No answer: unauthenticated, unavailable, or a bug.
    Fail(EngineError),
}

impl From<EngineError> for Stop {
    fn from(error: EngineError) -> Self {
        Stop::Fail(error)
    }
}

impl<R: Rail> Admission<R> {
    /// Admission over `pool` and `rail`. `quote` is the fee legs every Canton payment must sign now,
    /// as on the wire; empty when there is no fee.
    pub fn new(pool: PgPool, rail: R, quote: Vec<FeeLeg>) -> Self {
        Admission { pool, rail, quote }
    }

    /// The fee legs a payment on `rail` must sign now; `None` for a rail we don't serve.
    pub fn quote(&self, rail: &str) -> Option<&[FeeLeg]> {
        (rail == CANTON).then_some(self.quote.as_slice())
    }

    /// Admits one signed payment, or refuses it with a reason (`POST /v1/payments`). The
    /// same payment again gets the first answer back.
    pub async fn submit_payment(
        &self,
        submitted: SubmittedPayment,
    ) -> Result<PaymentAnswer, EngineError> {
        let mut conn = self.pool.acquire().await.map_err(db)?;
        let payment = match self.authenticate(&mut conn, &submitted).await {
            Ok(payment) => payment,
            Err(Stop::Refuse(reason)) => return Ok(refused(reason, None)),
            Err(Stop::Fail(error)) => return Err(error),
        };
        let quote = self.resolved_quote(&mut conn).await?;
        let key = submitted.payment_id.as_str();
        // A repeat needs no ledger: its answer is already here.
        let repeat = reads::earlier_signature(&mut conn, payment.delegation.agent, key)
            .await
            .map_err(store)?
            .is_some();
        drop(conn);
        let holdings = if repeat {
            Vec::new()
        } else {
            self.holdings(&payment).await?
        };

        let request = request_json(&submitted, &payment.signature_hex);
        let mut tx = self.pool.begin().await.map_err(db)?;
        let locked = reads::lock_delegation(&mut tx, payment.delegation.id)
            .await
            .map_err(store)?;

        // D87: a repeat gets the first answer.
        if let Some(earlier) = reads::earlier_signature(&mut tx, payment.delegation.agent, key)
            .await
            .map_err(store)?
        {
            let answer = if earlier == payment.signature_hex {
                self.answer_for(&mut tx, &payment, key).await?
            } else {
                refused(Reason::InvalidRequest, None)
            };
            tx.rollback().await.map_err(db)?;
            return Ok(answer);
        }

        let organisation = payment.delegation.organisation;
        let agent = payment.delegation.agent;
        let receiver = reads::receiver(
            &mut tx,
            organisation,
            CANTON,
            payment.fields.receiver.as_str(),
        )
        .await
        .map_err(store)?;
        let budget = reads::budget(&mut tx, organisation, agent, payment.instrument)
            .await
            .map_err(store)?;
        let duplicate = match (receiver, budget) {
            (Some(receiver), Some(budget)) => reads::recent_duplicate(
                &mut tx,
                agent,
                receiver,
                payment.fields.amount.get(),
                payment.fields.memo.as_str(),
                budget.duplicate_window_seconds,
            )
            .await
            .map_err(store)?,
            _ => false,
        };
        let snapshot = snapshot(
            locked,
            receiver.is_some(),
            budget.is_some(),
            quote,
            duplicate,
        )?;
        let signed = Signed {
            sender: payment.fields.sender.as_str().to_owned(),
            provider: payment.fields.provider.as_str().to_owned(),
            nonce: payment.fields.nonce.get(),
            expiry_micros: payment.fields.expiry.get(),
            fees: payment.fees.clone(),
        };

        let next_nonce = match checks::decide(&signed, &snapshot) {
            Verdict::Refuse { reason, next_nonce } => {
                return self
                    .refuse(tx, &payment, key, &request, reason, next_nonce)
                    .await;
            }
            Verdict::Pass { next_nonce } => next_nonce,
        };
        let (Some(receiver), Some(budget)) = (receiver, budget) else {
            return Err(internal("the checks passed without a receiver or a budget"));
        };

        let intent = self.insert_intent(&mut tx, &payment, key, receiver).await?;
        let limit = match self.hold(&mut tx, &payment, intent, budget).await? {
            Some(reason) => Some(reason),
            None => self.reserve(&mut tx, &payment, intent, holdings).await?,
        };
        if let Some(reason) = limit {
            // It refuses the whole payment: nothing of it stays (D88 steps 13 and 14).
            tx.rollback().await.map_err(db)?;
            let tx = self.pool.begin().await.map_err(db)?;
            return self
                .refuse(tx, &payment, key, &request, reason, signed.nonce)
                .await;
        }
        decisions::record(
            &mut tx,
            &NewDecision {
                organisation,
                agent,
                idempotency_key: key,
                rail: Some(CANTON),
                outcome: Outcome::Admitted(intent),
                request_json: &request,
                model: None,
            },
        )
        .await
        .map_err(store)?;
        tx.commit().await.map_err(db)?;
        Ok(PaymentAnswer {
            status: PaymentStatus::Pending,
            reason: None,
            next_nonce: Some(next_nonce),
            details: None,
        })
    }

    /// Step 1 (D86): the delegation, the instruments, the fields, the signature. Writes
    /// nothing.
    async fn authenticate(
        &self,
        conn: &mut PgConnection,
        submitted: &SubmittedPayment,
    ) -> Result<Authenticated, Stop> {
        if submitted.rail != CANTON {
            return Err(Stop::Refuse(Reason::InvalidRequest));
        }
        let p = &submitted.payment;
        let delegation = reads::delegation(conn, CANTON, &p.registration_id)
            .await
            .map_err(store)?
            .ok_or(Stop::Fail(EngineError::Unauthenticated))?;

        let (instrument, ledger_instrument) =
            listed(conn, &p.instrument_admin, &p.instrument_id).await?;
        let decimals = ledger_instrument.decimals();
        let mut fees = Vec::with_capacity(p.fees.len());
        let mut signed_fees = Vec::with_capacity(p.fees.len());
        for leg in &p.fees {
            let (id, fee_instrument) =
                listed(conn, &leg.instrument_admin, &leg.instrument_id).await?;
            let amount = Amount::parse(&leg.amount, fee_instrument.decimals()).map_err(invalid)?;
            fees.push(Fee {
                instrument: id,
                amount,
            });
            signed_fees.push(SignedFee {
                instrument: fee_instrument,
                amount,
            });
        }

        let amount = Amount::parse(&p.amount, decimals).map_err(invalid)?;
        let expiry = i64::try_from(p.expiry_micros).map_err(invalid)?;
        let fields = PaymentFields {
            sender: PartyId::new(p.sender.as_str()).map_err(invalid)?,
            provider: PartyId::new(p.provider.as_str()).map_err(invalid)?,
            registration_id: RegistrationId::new(p.registration_id.as_str()).map_err(invalid)?,
            receiver: PartyId::new(p.receiver.as_str()).map_err(invalid)?,
            amount: PositiveAmount::new(amount).map_err(invalid)?,
            instrument: ledger_instrument,
            fees: SignedFees::new(signed_fees).map_err(invalid)?,
            nonce: Nonce::new(p.nonce).map_err(invalid)?,
            expiry: ExpiryMicros::new(expiry).map_err(invalid)?,
            memo: Memo::new(p.memo.as_str()).map_err(invalid)?,
        };
        // The canonical message allows an empty memo; admission doesn't (BUILD_README §2).
        if fields.memo.is_empty() {
            return Err(Stop::Refuse(Reason::InvalidRequest));
        }

        let needs = funds::needs(
            std::iter::once((instrument, fields.instrument.clone(), amount)).chain(
                fees.iter()
                    .zip(fields.fees.as_slice())
                    .map(|(fee, signed)| (fee.instrument, signed.instrument.clone(), fee.amount)),
            ),
        )
        .map_err(invalid)?;

        let signature = AgentSignature::from_der_hex(&submitted.signature)
            .map_err(|_| Stop::Fail(EngineError::Unauthenticated))?;
        let key = AgentPublicKey::from_der_hex(&delegation.agent_key)
            .map_err(|error| Stop::Fail(internal(format!("a stored agent key: {error}"))))?;
        CantonV3::verify(&key, &fields, &signature)
            .map_err(|_| Stop::Fail(EngineError::Unauthenticated))?;

        Ok(Authenticated {
            delegation,
            fields,
            instrument,
            fees,
            needs,
            signature_hex: signature.to_der_hex(),
        })
    }

    /// What the organisation's account holds now of the instruments the payment spends.
    async fn holdings(&self, payment: &Authenticated) -> Result<Vec<Holding>, EngineError> {
        let instruments: Vec<Instrument> = payment
            .needs
            .iter()
            .map(|need| need.instrument.clone())
            .collect();
        self.rail
            .holdings(&payment.delegation.account, &instruments)
            .await
            .map_err(|error| EngineError::Unavailable(format!("holdings: {}", error.detail())))
    }

    /// Step 14: reserves enough of `holdings` for the amount and the fees. `Some(reason)`
    /// when they don't cover it; the caller rolls back.
    async fn reserve(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        payment: &Authenticated,
        intent: IntentId,
        holdings: Vec<Holding>,
    ) -> Result<Option<Reason>, EngineError> {
        let mut free = Free::of(tx, holdings).await.map_err(store)?;
        let nothing_held = std::collections::HashMap::new();
        let covered = funds::cover(
            tx,
            payment.delegation.organisation,
            intent,
            &payment.needs,
            &nothing_held,
            &mut free,
        )
        .await
        .map_err(store)?;
        Ok(match covered {
            Cover::Full(_) => None,
            Cover::Short => Some(Reason::InsufficientFunds),
        })
    }

    /// The quote in base units, each leg's instrument looked up. A leg we can't read is a
    /// mistake in the settings: a bug, not the agent's fault.
    async fn resolved_quote(&self, conn: &mut PgConnection) -> Result<Vec<Fee>, EngineError> {
        let mut quote = Vec::with_capacity(self.quote.len());
        for leg in &self.quote {
            let listed = reads::instrument(conn, CANTON, &leg.instrument_admin, &leg.instrument_id)
                .await
                .map_err(store)?
                .ok_or_else(|| {
                    internal(format!(
                        "the fee quote names {}:{}, which we don't list",
                        leg.instrument_admin, leg.instrument_id
                    ))
                })?;
            let decimals = Decimals::new(listed.decimals)
                .map_err(|error| internal(format!("instrument decimals: {error}")))?;
            let amount = Amount::parse(&leg.amount, decimals)
                .map_err(|error| internal(format!("the fee quote's amount: {error}")))?;
            quote.push(Fee {
                instrument: listed.id,
                amount,
            });
        }
        Ok(quote)
    }

    /// Stores the intent and its fees, in signed order.
    async fn insert_intent(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        payment: &Authenticated,
        key: &str,
        receiver: ReceiverId,
    ) -> Result<IntentId, EngineError> {
        let signature = hex::decode(&payment.signature_hex)
            .map_err(|error| internal(format!("our own hex: {error}")))?;
        let fees: Vec<(InstrumentId, Amount)> = payment
            .fees
            .iter()
            .map(|fee| (fee.instrument, fee.amount))
            .collect();
        let nonce = i64::try_from(payment.fields.nonce.get())
            .map_err(|_| internal("a nonce above Daml's Int passed lg-core"))?;
        let inserted = intents::insert(
            tx,
            &NewIntent {
                organisation: payment.delegation.organisation,
                agent: payment.delegation.agent,
                rail: CANTON,
                delegation: payment.delegation.id,
                receiver,
                instrument: payment.instrument,
                idempotency_key: key,
                nonce,
                amount: payment.fields.amount.get(),
                expiry_micros: payment.fields.expiry.get(),
                memo: payment.fields.memo.as_str(),
                signature: &signature,
                fees: &fees,
            },
        )
        .await
        .map_err(store)?;
        match inserted {
            Inserted::New(intent) => Ok(intent),
            // Under the delegation's lock, with no decision for this payment id, there
            // can't be an intent for it either: they are written together.
            Inserted::Repeat(_) | Inserted::KeyReused(_) => {
                Err(internal("an intent without its decision"))
            }
        }
    }

    /// Step 13: the amount and any fee in the payment's instrument on its budget; each
    /// fee in another instrument on that instrument's budget (D93). Budgets are locked in
    /// id order (D89). `Some(reason)` when a limit refuses; the caller rolls back.
    async fn hold(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        payment: &Authenticated,
        intent: IntentId,
        budget: AgentBudget,
    ) -> Result<Option<Reason>, EngineError> {
        let organisation = payment.delegation.organisation;
        let agent = payment.delegation.agent;
        let mut plan: Vec<(BudgetId, Amount, Amount)> = vec![(
            budget.id,
            payment.fields.amount.get(),
            fee_in(&payment.fees, payment.instrument),
        )];
        for fee in payment
            .fees
            .iter()
            .filter(|fee| fee.instrument != payment.instrument)
        {
            match reads::budget(tx, organisation, agent, fee.instrument)
                .await
                .map_err(store)?
            {
                Some(fee_budget) => plan.push((fee_budget.id, Amount::default(), fee.amount)),
                None => return Ok(Some(Reason::NoBudget)),
            }
        }
        plan.sort_by_key(|(budget, _, _)| *budget);
        for (budget, amount, fee) in plan {
            let outcome = budgets::hold(
                tx,
                &NewHold {
                    organisation,
                    agent,
                    budget,
                    intent,
                    amount,
                    fee,
                },
            )
            .await
            .map_err(store)?;
            if let Some(reason) = outcome.refusal_reason() {
                return Ok(Some(reason));
            }
        }
        Ok(None)
    }

    /// Records a refusal in `tx` and commits. If this payment id already has a decision
    /// (a copy that raced this one, D87), the first one stands and is the answer.
    async fn refuse(
        &self,
        mut tx: Transaction<'_, Postgres>,
        payment: &Authenticated,
        key: &str,
        request: &str,
        reason: Reason,
        next_nonce: u64,
    ) -> Result<PaymentAnswer, EngineError> {
        let recorded = decisions::record(
            &mut tx,
            &NewDecision {
                organisation: payment.delegation.organisation,
                agent: payment.delegation.agent,
                idempotency_key: key,
                rail: Some(CANTON),
                outcome: Outcome::Refused(reason),
                request_json: request,
                model: None,
            },
        )
        .await
        .map_err(store)?;
        let answer = if recorded {
            refused(reason, Some(next_nonce))
        } else {
            self.answer_for(&mut tx, payment, key).await?
        };
        tx.commit().await.map_err(db)?;
        Ok(answer)
    }

    /// The answer for a payment that already has a decision, as it stands now.
    async fn answer_for(
        &self,
        conn: &mut PgConnection,
        payment: &Authenticated,
        key: &str,
    ) -> Result<PaymentAnswer, EngineError> {
        let record = decisions::find_payment(conn, payment.delegation.agent, key)
            .await
            .map_err(store)?
            .ok_or_else(|| internal("a decision that can't be found"))?;
        answer_from(&record)
    }
}

/// What the store knows about a payment, as the agent is told it: for a repeat here, and
/// for `payment_status`.
pub(super) fn answer_from(record: &PaymentRecord) -> Result<PaymentAnswer, EngineError> {
    if let Some(reason) = record.refused {
        return Ok(refused(reason, None));
    }
    let (status, reason) = match record.intent_status.as_deref() {
        Some("pending" | "draining") => (PaymentStatus::Pending, None),
        Some("executed") => (PaymentStatus::Settled, None),
        Some("dropped") => (PaymentStatus::Failed, record.drop_reason),
        other => return Err(internal(format!("an admitted payment in state {other:?}"))),
    };
    let details = match (
        &record.receiver,
        record.amount,
        &record.memo,
        record.decimals,
    ) {
        (Some(receiver), Some(amount), Some(memo), Some(decimals)) => {
            let decimals = Decimals::new(decimals)
                .map_err(|error| internal(format!("instrument decimals: {error}")))?;
            Some(PaymentDetails {
                receiver: receiver.clone(),
                amount: amount.to_plain_string(decimals),
                memo: memo.clone(),
            })
        }
        _ => None,
    };
    Ok(PaymentAnswer {
        status,
        reason,
        next_nonce: None,
        details,
    })
}

/// An instrument we list on Canton, both as our row and as `lg-core` reads it. Not
/// listed: `no_budget`, before authentication, so nothing is recorded (D86, D94).
async fn listed(
    conn: &mut PgConnection,
    admin: &str,
    id: &str,
) -> Result<(InstrumentId, Instrument), Stop> {
    let row = reads::instrument(conn, CANTON, admin, id)
        .await
        .map_err(store)?
        .ok_or(Stop::Refuse(Reason::NoBudget))?;
    let decimals = Decimals::new(row.decimals)
        .map_err(|error| Stop::Fail(internal(format!("instrument decimals: {error}"))))?;
    let instrument = Instrument::new(
        PartyId::new(admin).map_err(invalid)?,
        LedgerInstrumentId::new(id).map_err(invalid)?,
        decimals,
    )
    .map_err(invalid)?;
    Ok((row.id, instrument))
}

/// What the checks see, from what was read under the lock.
fn snapshot(
    locked: Locked,
    receiver_allowed: bool,
    has_budget: bool,
    quote: Vec<Fee>,
    duplicate: bool,
) -> Result<Snapshot, EngineError> {
    let agent = match locked.agent_status.as_str() {
        "pending" => AgentStatus::Pending,
        "active" => AgentStatus::Active,
        "revoked" => AgentStatus::Revoked,
        other => return Err(internal(format!("agent status {other:?}"))),
    };
    let delegation = match locked.delegation_status.as_str() {
        "prepared" => DelegationStatus::Prepared,
        "active" => DelegationStatus::Active,
        "archived" => DelegationStatus::Archived,
        other => return Err(internal(format!("delegation status {other:?}"))),
    };
    let account = match locked.account_status.as_str() {
        "pending" => AccountStatus::Pending,
        "active" => AccountStatus::Active,
        "failed" => AccountStatus::Failed,
        other => return Err(internal(format!("rail account status {other:?}"))),
    };
    let unsigned = |value: i64, what: &str| {
        u64::try_from(value).map_err(|_| internal(format!("a negative {what}")))
    };
    Ok(Snapshot {
        now_micros: locked.now_micros,
        agent,
        max_expiry_seconds: u32::try_from(locked.max_expiry_seconds)
            .map_err(|_| internal("a negative maximum expiry"))?,
        delegation,
        sender: locked.sender,
        provider: locked.provider,
        account,
        ledger_nonce: unsigned(locked.ledger_nonce, "ledger nonce")?,
        highest_live_nonce: locked
            .highest_live_nonce
            .map(|nonce| unsigned(nonce, "live nonce"))
            .transpose()?,
        live_count: u32::try_from(locked.live_count)
            .map_err(|_| internal("a live count out of range"))?,
        receiver_allowed,
        has_budget,
        quote,
        duplicate,
    })
}

/// The fee signed in `instrument`, or zero.
fn fee_in(fees: &[Fee], instrument: InstrumentId) -> Amount {
    fees.iter()
        .find(|fee| fee.instrument == instrument)
        .map(|fee| fee.amount)
        .unwrap_or_default()
}

/// What the decision keeps of the request (`decisions.request`): the payment as it
/// arrived, with its signature in canonical hex, so a repeat can be recognised (D87).
fn request_json(submitted: &SubmittedPayment, signature_hex: &str) -> String {
    let p = &submitted.payment;
    let fees: Vec<serde_json::Value> = p
        .fees
        .iter()
        .map(|leg| {
            serde_json::json!({
                "instrument_admin": leg.instrument_admin,
                "instrument_id": leg.instrument_id,
                "amount": leg.amount,
            })
        })
        .collect();
    serde_json::json!({
        "payment_id": submitted.payment_id.as_str(),
        "rail": submitted.rail,
        "payment": {
            "sender": p.sender,
            "provider": p.provider,
            "registration_id": p.registration_id,
            "receiver": p.receiver,
            "amount": p.amount,
            "instrument_admin": p.instrument_admin,
            "instrument_id": p.instrument_id,
            "fees": fees,
            "nonce": p.nonce,
            "expiry_micros": p.expiry_micros,
            "memo": p.memo,
        },
        "signature": signature_hex,
    })
    .to_string()
}

pub(super) fn refused(reason: Reason, next_nonce: Option<u64>) -> PaymentAnswer {
    PaymentAnswer {
        status: PaymentStatus::Refused,
        reason: Some(reason),
        next_nonce,
        details: None,
    }
}

/// A field `lg-core` won't read: `invalid_request`, before authentication (D86).
fn invalid<E>(_: E) -> Stop {
    Stop::Refuse(Reason::InvalidRequest)
}

pub(super) fn internal(detail: impl Into<String>) -> EngineError {
    EngineError::Internal(detail.into())
}

pub(super) fn store(error: StoreError) -> EngineError {
    match error {
        StoreError::Unavailable(detail) | StoreError::Retry(detail) => {
            EngineError::Unavailable(detail)
        }
        other => EngineError::Internal(other.to_string()),
    }
}

pub(super) fn db<E: Into<StoreError>>(error: E) -> EngineError {
    store(error.into())
}
