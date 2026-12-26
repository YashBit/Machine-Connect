//! The key scenario's research firm, shared by the engine's payment tests: an active agent
//! with a real key and a CC budget of 50 per payment and 500 per rolling day, one approved
//! vendor, and a scripted ledger ([`FakeRail`]) with the agent's delegation and the firm's
//! holdings on it. Every payment here is really signed and really checked.

#![allow(clippy::unwrap_used, dead_code, missing_docs)]

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lg_core::canton_v3::{
    ExpiryMicros, Instrument, InstrumentId as LedgerInstrumentId, Memo, Nonce, PartyId,
    PaymentFields, RegistrationId, SignedFee, SignedFees, canonical_message,
};
use lg_core::request_v1::{self, RequestFields};
use lg_core::{Amount, Decimals, PaymentId, PaymentStatus, PositiveAmount, Reason};
use lg_engine::admission::Admission;
use lg_engine::agent_api::{AgentRequest, CantonPayment, FeeLeg, PaymentAnswer, SubmittedPayment};
use lg_rail::Holding;
use lg_store::ids::IntentId;
use lg_store::{PgPool, Uuid};
use lg_testkit::db::{self, World, cc};
use lg_testkit::{FakeRail, TestAgentKey};

pub const DSO: &str = "DSO::1220dso";
pub const PROVIDER: &str = "c8-validator::1220c8";

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_NONCE: AtomicU64 = AtomicU64::new(1);

/// A fresh payment id, as the SDK makes one.
pub fn new_id() -> PaymentId {
    let n = NEXT_ID.fetch_add(1, Ordering::SeqCst);
    PaymentId::parse(&format!("pay_{}", Uuid::from_u128(u128::from(n)))).unwrap()
}

/// A fresh request nonce, as the SDK makes one.
pub fn new_nonce() -> String {
    format!("nonce-{:016}", NEXT_NONCE.fetch_add(1, Ordering::SeqCst))
}

/// What `payment_id` looks like to the firm's agent now, asked with a fresh request.
pub async fn status(
    firm: &Firm,
    admission: &Admission<Arc<FakeRail>>,
    payment_id: &PaymentId,
) -> PaymentAnswer {
    let request = firm.ask(&firm.key, payment_id, now_seconds(), &new_nonce());
    admission
        .payment_status(request, payment_id.clone())
        .await
        .unwrap()
}

/// Seconds since the epoch, now.
pub fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// Microseconds since the epoch, `minutes` from now.
pub fn in_minutes(minutes: u64) -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_micros();
    u64::try_from(now).unwrap() + minutes * 60_000_000
}

pub fn admitted(next_nonce: u64) -> PaymentAnswer {
    PaymentAnswer {
        status: PaymentStatus::Pending,
        reason: None,
        next_nonce: Some(next_nonce),
        details: None,
    }
}

pub fn refused(reason: Reason, next_nonce: Option<u64>) -> PaymentAnswer {
    PaymentAnswer {
        status: PaymentStatus::Refused,
        reason: Some(reason),
        next_nonce,
        details: None,
    }
}

/// A fee leg in an instrument of `DSO`'s.
pub fn leg(instrument_id: &str, amount: &str) -> FeeLeg {
    FeeLeg {
        instrument_admin: DSO.to_owned(),
        instrument_id: instrument_id.to_owned(),
        amount: amount.to_owned(),
    }
}

/// An instrument of `DSO`'s, as the ledger names it. Every one here has 10 decimals.
pub fn instrument(id: &str) -> Instrument {
    Instrument::new(
        PartyId::new(DSO).unwrap(),
        LedgerInstrumentId::new(id).unwrap(),
        Decimals::DAML_DECIMAL,
    )
    .unwrap()
}

/// The signed fields, as the SDK builds them. Every instrument here has 10 decimals.
pub fn fields(p: &CantonPayment) -> PaymentFields {
    let decimals = Decimals::DAML_DECIMAL;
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
pub fn sign_as(key: &TestAgentKey, payment: CantonPayment, id: PaymentId) -> SubmittedPayment {
    let message = canonical_message(&fields(&payment));
    SubmittedPayment {
        payment_id: id,
        rail: "canton".to_owned(),
        signature: key.sign(message.as_bytes()).to_der_hex(),
        payment,
    }
}

/// Another of the firm's agents.
pub struct Agent {
    pub id: Uuid,
    pub key: TestAgentKey,
    pub registration_id: String,
}

/// A number no other test here uses.
fn rand_id() -> u128 {
    u128::from(NEXT_ID.fetch_add(1, Ordering::SeqCst))
}

/// The research firm, with its agent's real key and the names its payments sign.
pub struct Firm {
    pub pool: PgPool,
    pub world: World,
    pub rail: Arc<FakeRail>,
    pub key: TestAgentKey,
    pub registration_id: String,
    pub sender: String,
    pub vendor: String,
}

impl Firm {
    /// The firm, with 1000 CC in holdings of 50.
    pub async fn new(pool: &PgPool) -> Firm {
        Firm::with_holdings(pool, &[50; 20]).await
    }

    /// The firm, holding these amounts of CC.
    pub async fn with_holdings(pool: &PgPool, holdings: &[i128]) -> Firm {
        Firm::on(Arc::new(FakeRail::new(PROVIDER)), pool, holdings).await
    }

    /// Another firm in the same database, with 1000 CC on the same ledger.
    pub async fn beside(other: &Firm) -> Firm {
        Firm::on(other.rail.clone(), &other.pool, &[50; 20]).await
    }

    async fn on(rail: Arc<FakeRail>, pool: &PgPool, holdings: &[i128]) -> Firm {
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
        rail.register(&sender, &registration_id, &key.public_key());
        let firm = Firm {
            pool: pool.clone(),
            world,
            rail,
            key,
            registration_id,
            sender,
            vendor,
        };
        for whole in holdings {
            firm.fund("Amulet", *whole);
        }
        firm
    }

    /// One more holding of `whole` in an instrument of `DSO`'s.
    pub fn fund(&self, instrument_id: &str, whole: i128) -> Holding {
        self.rail
            .fund(&self.sender, &instrument(instrument_id), cc(whole))
    }

    pub fn admission(&self, quote: Vec<FeeLeg>) -> Admission<Arc<FakeRail>> {
        Admission::new(self.pool.clone(), self.rail.clone(), quote)
    }

    /// A CC payment to the firm's vendor, valid for five minutes, with no fee.
    pub fn payment(&self, amount: &str, nonce: u64, memo: &str) -> CantonPayment {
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
    pub fn sign(&self, payment: CantonPayment) -> SubmittedPayment {
        sign_as(&self.key, payment, new_id())
    }

    /// `GET /v1/payments/{payment_id}` as the SDK signs it (`lg/request/v1`), by `key`.
    pub fn ask(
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

    /// Another active agent of the firm, with the same budget and its own delegation.
    pub async fn add_agent(&self, key: u64) -> Agent {
        let key = TestAgentKey::from_index(key);
        let registration_id = format!("reg-{}", Uuid::from_u128(rand_id()));
        let agent: Uuid = sqlx::query_scalar(
            "WITH agent AS (
                 INSERT INTO agents (organisation_id, name) VALUES ($1, 'another agent')
                 RETURNING organisation_id, id
             ), delegation AS (
                 INSERT INTO delegations (organisation_id, agent_id, rail, rail_account_id,
                                          registration_id, provider, agent_key)
                 SELECT a.organisation_id, a.id, 'canton', d.rail_account_id, $3, d.provider, $4
                 FROM agent a, delegations d WHERE d.id = $2
             )
             INSERT INTO budgets (organisation_id, agent_id, instrument_id, per_payment_limit,
                                  daily_limit, max_fee)
             SELECT a.organisation_id, a.id, b.instrument_id, b.per_payment_limit,
                    b.daily_limit, b.max_fee
             FROM agent a, budgets b WHERE b.id = $5
             RETURNING agent_id",
        )
        .bind(self.world.organisation.0)
        .bind(self.world.delegation.0)
        .bind(&registration_id)
        .bind(key.public_key().to_der_hex())
        .bind(self.world.budget.0)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        let mut conn = self.pool.acquire().await.unwrap();
        lg_store::agents::activate(
            &mut conn,
            self.world.organisation,
            lg_store::ids::AgentId(agent),
        )
        .await
        .unwrap();
        self.rail
            .register(&self.sender, &registration_id, &key.public_key());
        Agent {
            id: agent,
            key,
            registration_id,
        }
    }

    /// The intent admitted under `payment_id`.
    pub async fn intent(&self, payment_id: &PaymentId) -> IntentId {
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
    pub async fn count(&self, table: &str) -> i64 {
        sqlx::query_scalar(&format!("SELECT count(*) FROM {table} WHERE agent_id = $1"))
            .bind(self.world.agent.0)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    /// Everything held on `budget`, in base units, voided or not.
    pub async fn held(&self, budget: Uuid) -> Amount {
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
    pub async fn add_vendor(&self, label: &str) -> String {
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
    pub async fn add_instrument(&self, id: &str) -> Uuid {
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
    pub async fn add_budget(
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
