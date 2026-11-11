//! L1: admission and payment status (milestone 8, ADR 0008) against a real Postgres 18. Each test gets a
//! fresh database (`#[sqlx::test]`) holding the key scenario's research firm
//! (`lg_testkit::db::world`): an active agent with a CC budget of 50 per payment and 500
//! per rolling day, and one approved vendor. Its delegation's key is swapped for a test
//! key, so every payment here is really signed and really checked.
//!
//! Start the database first: `docker compose -f dev/compose.yml up -d --wait`
//! (`dev/README.md`).

#![allow(clippy::unwrap_used, missing_docs)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lg_core::canton_v3::{
    ExpiryMicros, Instrument, InstrumentId as LedgerInstrumentId, Memo, Nonce, PartyId,
    PaymentFields, RegistrationId, SignedFee, SignedFees, canonical_message,
};
use lg_core::request_v1::{self, RequestFields};
use lg_core::{Amount, Decimals, PaymentId, PaymentStatus, PositiveAmount, Reason};
use lg_engine::admission::Admission;
use lg_engine::agent_api::{
    AgentRequest, CantonPayment, EngineError, FeeLeg, PaymentAnswer, PaymentDetails,
    SubmittedPayment,
};
use lg_store::ids::IntentId;
use lg_store::{PgPool, Uuid, intents};
use lg_testkit::TestAgentKey;
use lg_testkit::db::{self, World, cc};

const DSO: &str = "DSO::1220dso";
const PROVIDER: &str = "c8-validator::1220c8";

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_NONCE: AtomicU64 = AtomicU64::new(1);

/// A fresh payment id, as the SDK makes one.
fn new_id() -> PaymentId {
    let n = NEXT_ID.fetch_add(1, Ordering::SeqCst);
    PaymentId::parse(&format!("pay_{}", Uuid::from_u128(u128::from(n)))).unwrap()
}

/// A fresh request nonce, as the SDK makes one.
fn new_nonce() -> String {
    format!("nonce-{:016}", NEXT_NONCE.fetch_add(1, Ordering::SeqCst))
}

/// What `payment_id` looks like to the firm's agent now, asked with a fresh request.
async fn status(firm: &Firm, admission: &Admission, payment_id: &PaymentId) -> PaymentAnswer {
    let request = firm.ask(&firm.key, payment_id, now_seconds(), &new_nonce());
    admission
        .payment_status(request, payment_id.clone())
        .await
        .unwrap()
}

/// Seconds since the epoch, now.
fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// Microseconds since the epoch, `minutes` from now.
fn in_minutes(minutes: u64) -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_micros();
    u64::try_from(now).unwrap() + minutes * 60_000_000
}

fn admitted(next_nonce: u64) -> PaymentAnswer {
    PaymentAnswer {
        status: PaymentStatus::Pending,
        reason: None,
        next_nonce: Some(next_nonce),
        details: None,
    }
}

fn refused(reason: Reason, next_nonce: Option<u64>) -> PaymentAnswer {
    PaymentAnswer {
        status: PaymentStatus::Refused,
        reason: Some(reason),
        next_nonce,
        details: None,
    }
}

/// A fee leg in an instrument of `DSO`'s.
fn leg(instrument_id: &str, amount: &str) -> FeeLeg {
    FeeLeg {
        instrument_admin: DSO.to_owned(),
        instrument_id: instrument_id.to_owned(),
        amount: amount.to_owned(),
    }
}

/// The signed fields, as the SDK builds them. Every instrument here has 10 decimals.
fn fields(p: &CantonPayment) -> PaymentFields {
    let decimals = Decimals::DAML_DECIMAL;
    let instrument = |id: &str| {
        Instrument::new(
            PartyId::new(DSO).unwrap(),
            LedgerInstrumentId::new(id).unwrap(),
            decimals,
        )
        .unwrap()
    };
    let fees = p
        .fees
        .iter()
        .map(|fee| SignedFee {
            instrument: instrument(&fee.instrument_id),
            amount: Amount::parse(&fee.amount, decimals).unwrap(),
        })
        .collect();
    PaymentFields {
        sender: PartyId::new(p.sender.as_str()).unwrap(),
        provider: PartyId::new(p.provider.as_str()).unwrap(),
        registration_id: RegistrationId::new(p.registration_id.as_str()).unwrap(),
        receiver: PartyId::new(p.receiver.as_str()).unwrap(),
        amount: PositiveAmount::new(Amount::parse(&p.amount, decimals).unwrap()).unwrap(),
        instrument: instrument(&p.instrument_id),
        fees: SignedFees::new(fees).unwrap(),
        nonce: Nonce::new(p.nonce).unwrap(),
        expiry: ExpiryMicros::new(i64::try_from(p.expiry_micros).unwrap()).unwrap(),
        memo: Memo::new(p.memo.as_str()).unwrap(),
    }
}

/// `payment`, signed by `key` under payment id `id`.
fn sign_as(key: &TestAgentKey, payment: CantonPayment, id: PaymentId) -> SubmittedPayment {
    let message = canonical_message(&fields(&payment));
    SubmittedPayment {
        payment_id: id,
        rail: "canton".to_owned(),
        signature: key.sign(message.as_bytes()).to_der_hex(),
        payment,
    }
}

/// The research firm, with its agent's real key and the names its payments sign.
struct Firm {
    pool: PgPool,
    world: World,
    key: TestAgentKey,
    registration_id: String,
    sender: String,
    vendor: String,
}

impl Firm {
    async fn new(pool: &PgPool) -> Firm {
        let world = db::world(pool).await;
        let key = TestAgentKey::from_index(7);
        sqlx::query("UPDATE delegations SET agent_key = $1 WHERE id = $2")
            .bind(key.public_key().to_der_hex())
            .bind(world.delegation.0)
            .execute(pool)
            .await
            .unwrap();
        let (registration_id, sender): (String, String) = sqlx::query_as(
            "SELECT d.registration_id, r.ledger_ref
             FROM delegations d JOIN rail_accounts r ON r.id = d.rail_account_id
             WHERE d.id = $1",
        )
        .bind(world.delegation.0)
        .fetch_one(pool)
        .await
        .unwrap();
        let vendor: String = sqlx::query_scalar("SELECT address FROM receivers WHERE id = $1")
            .bind(world.receiver.0)
            .fetch_one(pool)
            .await
            .unwrap();
        Firm {
            pool: pool.clone(),
            world,
            key,
            registration_id,
            sender,
            vendor,
        }
    }

    fn admission(&self, quote: Vec<FeeLeg>) -> Admission {
        Admission::new(self.pool.clone(), quote)
    }

    /// A CC payment to the firm's vendor, valid for five minutes, with no fee.
    fn payment(&self, amount: &str, nonce: u64, memo: &str) -> CantonPayment {
        CantonPayment {
            sender: self.sender.clone(),
            provider: PROVIDER.to_owned(),
            registration_id: self.registration_id.clone(),
            receiver: self.vendor.clone(),
            amount: amount.to_owned(),
            instrument_admin: DSO.to_owned(),
            instrument_id: "Amulet".to_owned(),
            fees: Vec::new(),
            nonce,
            expiry_micros: in_minutes(5),
            memo: memo.to_owned(),
        }
    }

    /// Signed by the agent, under a fresh payment id.
    fn sign(&self, payment: CantonPayment) -> SubmittedPayment {
        sign_as(&self.key, payment, new_id())
    }

    /// `GET /v1/payments/{payment_id}` as the SDK signs it (`lg/request/v1`), by `key`.
    fn ask(
        &self,
        key: &TestAgentKey,
        payment_id: &PaymentId,
        timestamp: u64,
        nonce: &str,
    ) -> AgentRequest {
        let path = format!("/v1/payments/{}", payment_id.as_str());
        let fields =
            RequestFields::new(&self.registration_id, timestamp, nonce, "GET", &path, b"").unwrap();
        AgentRequest {
            registration_id: self.registration_id.clone(),
            timestamp,
            nonce: nonce.to_owned(),
            signature: key
                .sign(request_v1::canonical_message(&fields).as_bytes())
                .to_der_hex(),
            method: "GET".to_owned(),
            path,
        }
    }

    /// The intent admitted under `payment_id`.
    async fn intent(&self, payment_id: &PaymentId) -> IntentId {
        let id: Uuid = sqlx::query_scalar(
            "SELECT id FROM intents WHERE agent_id = $1 AND idempotency_key = $2",
        )
        .bind(self.world.agent.0)
        .bind(payment_id.as_str())
        .fetch_one(&self.pool)
        .await
        .unwrap();
        IntentId(id)
    }

    /// The agent's rows in `table`, one of this file's literals.
    async fn count(&self, table: &str) -> i64 {
        sqlx::query_scalar(&format!("SELECT count(*) FROM {table} WHERE agent_id = $1"))
            .bind(self.world.agent.0)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    /// Everything held on `budget`, in base units, voided or not.
    async fn held(&self, budget: Uuid) -> Amount {
        let text: String = sqlx::query_scalar(
            "SELECT COALESCE(sum(amount), 0)::text FROM budget_holds WHERE budget_id = $1",
        )
        .bind(budget)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        Amount::from_units(text.parse().unwrap()).unwrap()
    }

    /// Another approved vendor; its address.
    async fn add_vendor(&self, label: &str) -> String {
        sqlx::query_scalar(
            "INSERT INTO receivers (organisation_id, rail, address, label)
             VALUES ($1, 'canton', 'vendor-' || gen_random_uuid(), $2)
             RETURNING address",
        )
        .bind(self.world.organisation.0)
        .bind(label)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// Lists another Canton instrument of `DSO`'s, with 10 decimals.
    async fn add_instrument(&self, id: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO instruments (rail, symbol, admin, ledger_id, decimals)
             VALUES ('canton', $1, $2, $1, 10)
             RETURNING id",
        )
        .bind(id)
        .bind(DSO)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// A budget for the agent in `instrument`, in base units.
    async fn add_budget(
        &self,
        instrument: Uuid,
        per_payment: i128,
        daily: i128,
        max_fee: i128,
    ) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO budgets (organisation_id, agent_id, instrument_id,
                                  per_payment_limit, daily_limit, max_fee)
             VALUES ($1, $2, $3, $4::text::numeric, $5::text::numeric, $6::text::numeric)
             RETURNING id",
        )
        .bind(self.world.organisation.0)
        .bind(self.world.agent.0)
        .bind(instrument)
        .bind(per_payment.to_string())
        .bind(daily.to_string())
        .bind(max_fee.to_string())
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn adm_01_nothing_is_recorded_before_the_payment_is_authenticated(pool: PgPool) {
    let firm = Firm::new(&pool).await;
    let admission = firm.admission(Vec::new());

    // Unauthenticated: a registration id nobody has, another key, a signature that
    // isn't one, and a signed payment changed afterwards.
    let mut unknown = firm.payment("10", 0, "invoice 1");
    unknown.registration_id = "no-such-registration".to_owned();
    let stranger = TestAgentKey::from_index(99);
    let forged = sign_as(&stranger, firm.payment("10", 0, "invoice 1"), new_id());
    let mut garbled = firm.sign(firm.payment("10", 0, "invoice 1"));
    garbled.signature = "3044".to_owned();
    let mut altered = firm.sign(firm.payment("10", 0, "invoice 1"));
    altered.payment.amount = "11".to_owned();
    for payment in [firm.sign(unknown), forged, garbled, altered] {
        assert_eq!(
            admission.submit_payment(payment).await,
            Err(EngineError::Unauthenticated)
        );
    }

    // Refused before the signature counts: another rail, a field lg-core won't read, an
    // empty memo, an instrument we don't list.
    let mut arc = firm.sign(firm.payment("10", 0, "invoice 1"));
    arc.rail = "arc".to_owned();
    let mut leading_zero = firm.sign(firm.payment("10", 0, "invoice 1"));
    leading_zero.payment.amount = "010".to_owned();
    let no_memo = firm.sign(firm.payment("10", 0, ""));
    let mut unlisted = firm.sign(firm.payment("10", 0, "invoice 1"));
    unlisted.payment.instrument_id = "CBTC".to_owned();
    for (payment, reason) in [
        (arc, Reason::InvalidRequest),
        (leading_zero, Reason::InvalidRequest),
        (no_memo, Reason::InvalidRequest),
        (unlisted, Reason::NoBudget),
    ] {
        assert_eq!(
            admission.submit_payment(payment).await,
            Ok(refused(reason, None))
        );
    }

    assert_eq!(firm.count("decisions").await, 0);
    assert_eq!(firm.count("intents").await, 0);
    // Nothing above used a nonce: the real payment is admitted at 0.
    assert_eq!(
        admission
            .submit_payment(firm.sign(firm.payment("10", 0, "invoice 1")))
            .await,
        Ok(admitted(1))
    );
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn adm_02_each_payment_id_gets_one_decision_and_the_first_stands(pool: PgPool) {
    let firm = Firm::new(&pool).await;
    let admission = firm.admission(Vec::new());

    let first = firm.sign(firm.payment("10", 0, "invoice 1"));
    assert_eq!(
        admission.submit_payment(first.clone()).await,
        Ok(admitted(1))
    );

    // The same payment again: the first answer, as the payment stands now.
    let again = admission.submit_payment(first.clone()).await.unwrap();
    assert_eq!(
        (again.status, again.reason, again.next_nonce),
        (PaymentStatus::Pending, None, None)
    );
    let details = again.details.unwrap();
    assert_eq!(
        (details.receiver, details.amount, details.memo),
        (firm.vendor.clone(), "10".to_owned(), "invoice 1".to_owned())
    );

    // A different payment under the same id: invalid, and nothing changes.
    let other = sign_as(
        &firm.key,
        firm.payment("12", 1, "invoice 2"),
        first.payment_id.clone(),
    );
    assert_eq!(
        admission.submit_payment(other).await,
        Ok(refused(Reason::InvalidRequest, None))
    );
    assert_eq!(
        (firm.count("decisions").await, firm.count("intents").await),
        (1, 1)
    );

    // A refused payment, repeated, is refused the same way, and recorded once.
    let mut to_a_stranger = firm.payment("10", 1, "invoice 3");
    to_a_stranger.receiver = "vendor-d::1220dd".to_owned();
    let refused_once = firm.sign(to_a_stranger);
    assert_eq!(
        admission.submit_payment(refused_once.clone()).await,
        Ok(refused(Reason::ReceiverNotAllowed, Some(1)))
    );
    assert_eq!(
        admission.submit_payment(refused_once).await,
        Ok(refused(Reason::ReceiverNotAllowed, None))
    );
    assert_eq!(firm.count("decisions").await, 2);

    // Two copies of one payment at once: one intent, and both told it is pending.
    let racing = firm.sign(firm.payment("10", 1, "invoice 4"));
    let (a, b) = tokio::join!(
        admission.submit_payment(racing.clone()),
        admission.submit_payment(racing)
    );
    for answer in [a.unwrap(), b.unwrap()] {
        assert_eq!(answer.status, PaymentStatus::Pending);
    }
    assert_eq!(firm.count("intents").await, 2);
    assert_eq!(firm.count("decisions").await, 3);
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn adm_03_a_refusal_writes_only_its_decision_and_uses_no_nonce(pool: PgPool) {
    let firm = Firm::new(&pool).await;
    let admission = firm.admission(Vec::new());

    // Refused by the budget hold, after the intent was written in the same transaction:
    // 60 CC is over the 50 CC limit for one payment.
    assert_eq!(
        admission
            .submit_payment(firm.sign(firm.payment("60", 0, "too big")))
            .await,
        Ok(refused(Reason::OverPaymentLimit, Some(0)))
    );
    // Refused by the checks: a nonce from the future.
    assert_eq!(
        admission
            .submit_payment(firm.sign(firm.payment("10", 5, "too early")))
            .await,
        Ok(refused(Reason::WrongNonce, Some(0)))
    );
    assert_eq!(firm.count("decisions").await, 2);
    assert_eq!(firm.count("intents").await, 0);
    assert_eq!(firm.count("budget_holds").await, 0);

    // Nonce 0 is still free.
    assert_eq!(
        admission
            .submit_payment(firm.sign(firm.payment("10", 0, "fits")))
            .await,
        Ok(admitted(1))
    );
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn adm_13_the_same_receiver_amount_and_memo_within_the_window_is_a_possible_duplicate(
    pool: PgPool,
) {
    let firm = Firm::new(&pool).await;
    let admission = firm.admission(Vec::new());
    let pay = |nonce: u64, memo: &str| firm.sign(firm.payment("10", nonce, memo));

    assert_eq!(
        admission.submit_payment(pay(0, "invoice 42")).await,
        Ok(admitted(1))
    );
    assert_eq!(
        admission.submit_payment(pay(1, "invoice 42")).await,
        Ok(refused(Reason::PossibleDuplicate, Some(1)))
    );
    // Another memo is another payment.
    assert_eq!(
        admission.submit_payment(pay(1, "invoice 43")).await,
        Ok(admitted(2))
    );

    // A dropped payment paid nothing, so it no longer counts.
    sqlx::query(
        "UPDATE intents SET status = 'dropped', drop_reason = 'expired', settled_at = now()
         WHERE agent_id = $1 AND memo = 'invoice 42'",
    )
    .bind(firm.world.agent.0)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        admission.submit_payment(pay(2, "invoice 42")).await,
        Ok(admitted(3))
    );

    // A window of 0 turns the check off.
    sqlx::query("UPDATE budgets SET duplicate_window_seconds = 0 WHERE id = $1")
        .bind(firm.world.budget.0)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        admission.submit_payment(pay(3, "invoice 42")).await,
        Ok(admitted(4))
    );
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn adm_14_amount_and_fees_are_held_on_the_budgets_of_their_own_instruments(pool: PgPool) {
    let firm = Firm::new(&pool).await;

    // A CC fee is held with the amount, on the CC budget.
    let admission = firm.admission(vec![leg("Amulet", "0.1")]);
    let mut with_fee = firm.payment("10", 0, "invoice 1");
    with_fee.fees = vec![leg("Amulet", "0.1")];
    assert_eq!(
        admission.submit_payment(firm.sign(with_fee)).await,
        Ok(admitted(1))
    );
    let cc_budget = firm.world.budget.0;
    assert_eq!(
        firm.held(cc_budget).await,
        Amount::from_units(cc(10).units() + cc(1).units() / 10).unwrap()
    );

    // A fee in another instrument goes on that instrument's budget.
    let eth = firm.add_instrument("cETH").await;
    let quote = vec![leg("cETH", "0.01")];
    let admission = firm.admission(quote.clone());
    let cross = || {
        let mut payment = firm.payment("10", 1, "invoice 2");
        payment.fees = quote.clone();
        firm.sign(payment)
    };
    // No cETH budget: nothing is held, not even the CC part.
    assert_eq!(
        admission.submit_payment(cross()).await,
        Ok(refused(Reason::NoBudget, Some(1)))
    );
    // A cETH budget whose largest fee is too small: the whole payment is refused.
    let eth_budget = firm
        .add_budget(eth, cc(50).units(), cc(500).units(), 1_000_000)
        .await;
    assert_eq!(
        admission.submit_payment(cross()).await,
        Ok(refused(Reason::OverMaxFee, Some(1)))
    );
    assert_eq!(firm.count("intents").await, 1);
    assert_eq!(firm.count("budget_holds").await, 1);

    // With room for the fee: one hold per budget.
    sqlx::query("UPDATE budgets SET max_fee = $1::text::numeric WHERE id = $2")
        .bind(cc(1).units().to_string())
        .bind(eth_budget)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(admission.submit_payment(cross()).await, Ok(admitted(2)));
    assert_eq!(
        firm.held(cc_budget).await,
        Amount::from_units(cc(20).units() + cc(1).units() / 10).unwrap()
    );
    assert_eq!(
        firm.held(eth_budget).await,
        Amount::from_units(cc(1).units() / 100).unwrap()
    );
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn adm_15_one_agents_payments_are_admitted_one_at_a_time(pool: PgPool) {
    let firm = Firm::new(&pool).await;
    let admission = firm.admission(Vec::new());

    // Two payments signing the same nonce, at once: one is admitted, the other is told
    // the next nonce.
    let (a, b) = tokio::join!(
        admission.submit_payment(firm.sign(firm.payment("10", 0, "first"))),
        admission.submit_payment(firm.sign(firm.payment("10", 0, "second")))
    );
    let mut answers = [a.unwrap(), b.unwrap()];
    answers.sort_by_key(|answer| answer.status == PaymentStatus::Refused);
    assert_eq!(answers, [admitted(1), refused(Reason::WrongNonce, Some(1))]);

    // The last of the day, raced for: 10 CC is held of a 50 CC day, so two payments of
    // 30 CC can't both fit, whichever arrives first.
    sqlx::query("UPDATE budgets SET daily_limit = per_payment_limit WHERE id = $1")
        .bind(firm.world.budget.0)
        .execute(&pool)
        .await
        .unwrap();
    let (c, d) = tokio::join!(
        admission.submit_payment(firm.sign(firm.payment("30", 1, "third"))),
        admission.submit_payment(firm.sign(firm.payment("30", 2, "fourth")))
    );
    let admitted_now = [c.unwrap(), d.unwrap()]
        .iter()
        .filter(|answer| answer.status == PaymentStatus::Pending)
        .count();
    assert_eq!(admitted_now, 1);
    assert!(firm.held(firm.world.budget.0).await <= cc(50));
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn adm_15_payments_in_two_instruments_with_crossed_fees_never_deadlock(pool: PgPool) {
    let firm = Firm::new(&pool).await;
    let eth = firm.add_instrument("cETH").await;
    firm.add_budget(eth, cc(50).units(), cc(500).units(), cc(1).units())
        .await;
    let quote = vec![leg("Amulet", "0.1"), leg("cETH", "0.01")];
    let admission = firm.admission(quote.clone());

    let mut in_cc = firm.payment("10", 0, "in CC");
    in_cc.fees = quote.clone();
    let mut in_eth = firm.payment("5", 0, "in cETH");
    in_eth.instrument_id = "cETH".to_owned();
    in_eth.fees = quote;
    let (a, b) = tokio::join!(
        admission.submit_payment(firm.sign(in_cc)),
        admission.submit_payment(firm.sign(in_eth))
    );
    // Both answered (a deadlock would be an error), and one nonce, one payment.
    let answers = [a.unwrap(), b.unwrap()];
    assert_eq!(
        answers
            .iter()
            .filter(|answer| answer.status == PaymentStatus::Pending)
            .count(),
        1
    );
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn adm_16_the_key_scenarios_budget_holds_end_to_end(pool: PgPool) {
    let firm = Firm::new(&pool).await;
    let admission = firm.admission(Vec::new());
    let vendors = [
        firm.vendor.clone(),
        firm.add_vendor("Vendor B").await,
        firm.add_vendor("Vendor C").await,
    ];

    // Ten payments of 50 CC across the three vendors: the whole 500 CC day.
    for (nonce, vendor) in (0..10u64).zip(vendors.iter().cycle()) {
        let mut payment = firm.payment("50", nonce, &format!("invoice {nonce}"));
        payment.receiver = vendor.clone();
        assert_eq!(
            admission.submit_payment(firm.sign(payment)).await,
            Ok(admitted(nonce + 1))
        );
    }
    assert_eq!(firm.held(firm.world.budget.0).await, cc(500));

    // An eleventh doesn't fit the rolling day; 60 CC is over the limit for one payment;
    // a fourth vendor isn't approved.
    let mut fourth_vendor = firm.payment("10", 10, "invoice 13");
    fourth_vendor.receiver = "vendor-d::1220dd".to_owned();
    for (payment, reason) in [
        (firm.payment("50", 10, "invoice 11"), Reason::OverDailyLimit),
        (
            firm.payment("60", 10, "invoice 12"),
            Reason::OverPaymentLimit,
        ),
        (fourth_vendor, Reason::ReceiverNotAllowed),
    ] {
        assert_eq!(
            admission.submit_payment(firm.sign(payment)).await,
            Ok(refused(reason, Some(10)))
        );
    }

    // The firm revokes the agent: its next payment is refused at once.
    sqlx::query("UPDATE agents SET status = 'revoked', revoked_at = now() WHERE id = $1")
        .bind(firm.world.agent.0)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        admission
            .submit_payment(firm.sign(firm.payment("1", 10, "after revoking")))
            .await,
        Ok(refused(Reason::AgentRevoked, Some(10)))
    );
    assert_eq!(firm.held(firm.world.budget.0).await, cc(500));
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn sts_01_a_status_request_must_be_the_agents_own_fresh_and_used_once(pool: PgPool) {
    let firm = Firm::new(&pool).await;
    let admission = firm.admission(Vec::new());
    let paid = firm.sign(firm.payment("10", 0, "invoice 1"));
    let id = paid.payment_id.clone();
    assert_eq!(admission.submit_payment(paid).await, Ok(admitted(1)));
    let now = now_seconds();

    // Unauthenticated: another key, a registration id nobody has, ten minutes stale or
    // ahead, a nonce too short to sign.
    let stranger = TestAgentKey::from_index(99);
    let mut unknown = firm.ask(&firm.key, &id, now, "nonce-unknown-0001");
    unknown.registration_id = "no-such-registration".to_owned();
    let mut short_nonce = firm.ask(&firm.key, &id, now, "nonce-short-00001");
    short_nonce.nonce = "short".to_owned();
    for request in [
        firm.ask(&stranger, &id, now, "nonce-stranger-0001"),
        unknown,
        firm.ask(&firm.key, &id, now - 600, "nonce-stale-00001"),
        firm.ask(&firm.key, &id, now + 600, "nonce-future-0001"),
        short_nonce,
    ] {
        assert_eq!(
            admission.payment_status(request, id.clone()).await,
            Err(EngineError::Unauthenticated)
        );
    }
    // None of them spent a nonce: the stranger's works for the agent, once.
    let mine = firm.ask(&firm.key, &id, now, "nonce-stranger-0001");
    let answer = admission
        .payment_status(mine.clone(), id.clone())
        .await
        .unwrap();
    assert_eq!(answer.status, PaymentStatus::Pending);
    assert_eq!(
        admission.payment_status(mine, id.clone()).await,
        Err(EngineError::Unauthenticated)
    );

    // A revoked agent may still ask.
    sqlx::query("UPDATE agents SET status = 'revoked', revoked_at = now() WHERE id = $1")
        .bind(firm.world.agent.0)
        .execute(&pool)
        .await
        .unwrap();
    let after = firm.ask(&firm.key, &id, now_seconds(), "nonce-revoked-0001");
    assert_eq!(
        admission.payment_status(after, id).await.unwrap().status,
        PaymentStatus::Pending
    );
    assert_eq!(firm.count("request_nonces").await, 2);
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn sts_02_an_agent_sees_its_own_payments_as_they_stand(pool: PgPool) {
    let firm = Firm::new(&pool).await;
    let admission = firm.admission(Vec::new());
    let known =
        |state: PaymentStatus, reason: Option<Reason>, amount: &str, memo: &str| PaymentAnswer {
            status: state,
            reason,
            next_nonce: None,
            details: Some(PaymentDetails {
                receiver: firm.vendor.clone(),
                amount: amount.to_owned(),
                memo: memo.to_owned(),
            }),
        };

    // Refused: the reason.
    let mut to_a_stranger = firm.payment("10", 0, "invoice 0");
    to_a_stranger.receiver = "vendor-d::1220dd".to_owned();
    let refused_one = firm.sign(to_a_stranger);
    let refused_id = refused_one.payment_id.clone();
    admission.submit_payment(refused_one).await.unwrap();
    assert_eq!(
        status(&firm, &admission, &refused_id).await,
        refused(Reason::ReceiverNotAllowed, None)
    );

    // Pending, then still pending while draining, then settled.
    let first = firm.sign(firm.payment("10", 0, "invoice 1"));
    let first_id = first.payment_id.clone();
    assert_eq!(admission.submit_payment(first).await, Ok(admitted(1)));
    let pending = known(PaymentStatus::Pending, None, "10", "invoice 1");
    assert_eq!(status(&firm, &admission, &first_id).await, pending);
    let batch = db::batch(&pool, &firm.world).await;
    let intent = firm.intent(&first_id).await;
    let mut conn = pool.acquire().await.unwrap();
    assert_eq!(
        intents::take_into_batch(&mut conn, batch, &[intent])
            .await
            .unwrap(),
        1
    );
    assert_eq!(status(&firm, &admission, &first_id).await, pending);
    assert_eq!(
        intents::mark_executed(&mut conn, batch, &[intent])
            .await
            .unwrap(),
        1
    );
    // The drain moves the ledger nonce on as a payment executes (milestone 9); by hand here.
    sqlx::query("UPDATE delegations SET ledger_nonce = 1 WHERE id = $1")
        .bind(firm.world.delegation.0)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        status(&firm, &admission, &first_id).await,
        known(PaymentStatus::Settled, None, "10", "invoice 1")
    );

    // Dropped: failed, with the reason.
    let second = firm.sign(firm.payment("12", 1, "invoice 2"));
    let second_id = second.payment_id.clone();
    assert_eq!(admission.submit_payment(second).await, Ok(admitted(2)));
    let dropped = firm.intent(&second_id).await;
    assert_eq!(
        intents::drop_intents(&mut conn, &[dropped], "expired")
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        status(&firm, &admission, &second_id).await,
        known(
            PaymentStatus::Failed,
            Some(Reason::Expired),
            "12",
            "invoice 2"
        )
    );

    // Never seen, and another agent's payment: not received.
    let other_firm = Firm::new(&pool).await;
    let theirs = other_firm.sign(other_firm.payment("10", 0, "their invoice"));
    let their_id = theirs.payment_id.clone();
    assert_eq!(
        other_firm
            .admission(Vec::new())
            .submit_payment(theirs)
            .await,
        Ok(admitted(1))
    );
    for id in [new_id(), their_id] {
        assert_eq!(
            status(&firm, &admission, &id).await,
            refused(Reason::NotReceived, None)
        );
    }
}
