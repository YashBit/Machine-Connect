//! L2: the complete run (milestones 7 and 9): an organisation opens its account, registers
//! its AI agent and the agent pays a vendor, all through the HTTP API, with the background
//! worker running beside it as `liquid-gate-worker` runs it. The ledger is scripted
//! ([`FakeAuthority`] over a [`FakeRail`]); the database is a fresh Postgres.
//!
//! The same run against a real Canton network is `l4_complete_run.rs` (LNT-02).
//!
//! Start the database first: `docker compose -f dev/compose.yml up -d --wait`.

#![allow(clippy::unwrap_used, missing_docs)]

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use lg_core::canton_v3::{
    ExpiryMicros, Instrument, InstrumentId, Memo, Nonce, PartyId, PaymentFields, RegistrationId,
    SignedFees, canonical_message,
};
use lg_core::request_v1::{self, RequestFields};
use lg_core::{Amount, Decimals, PositiveAmount};
use lg_engine::admin;
use lg_engine::admission::Admission;
use lg_engine::grants::SettleSigned;
use lg_engine::keys::{KeyMode, Pepper};
use lg_engine::onboarding::{Onboarding, Settings};
use lg_engine::payments::{self, Payments, SendDue, SettleDue};
use lg_rail::UnknownKind;
use lg_store::PgPool;
use lg_testkit::{FakeAuthority, FakeRail, Opening, SubmitFault, TestAgentKey, TestOrgKey, db};
use lg_worker::{Pace, Worker};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use tower::ServiceExt;

const DSO: &str = "DSO::1220dso";
const PROVIDER: &str = "c8-validator::1220c8";
const VENDOR: &str = "vendor-a::1220aa";
const QUICK: Pace = Pace {
    idle: Duration::from_millis(20),
    slowest: Duration::from_millis(100),
};

fn canton_coin() -> Instrument {
    Instrument::new(
        PartyId::new(DSO).unwrap(),
        InstrumentId::new("Amulet").unwrap(),
        Decimals::DAML_DECIMAL,
    )
    .unwrap()
}

struct Api {
    app: Router,
    api_key: String,
    org_key: TestOrgKey,
}

impl Api {
    async fn send(&self, request: Request<Body>) -> Value {
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        assert!(status.is_success(), "{status}: {body}");
        body
    }

    /// As the organisation, with its API key.
    async fn organisation(&self, method: &str, path: &str, body: Value) -> Value {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header("authorization", format!("Bearer {}", self.api_key))
            .header("content-type", "application/json")
            .body(if body.is_null() {
                Body::empty()
            } else {
                Body::from(body.to_string())
            })
            .unwrap();
        self.send(request).await
    }

    /// Signs a signing request with the organisation's own key, and sends the signature.
    async fn sign(&self, request: &Value) -> Value {
        let hash = hex::decode(request["hash_hex"].as_str().unwrap()).unwrap();
        let path = format!(
            "/v1/signing-requests/{}",
            request["signing_request_id"].as_str().unwrap()
        );
        let body = json!({"signature_hex": self.org_key.sign_hex(&hash)});
        self.organisation("POST", &path, body).await
    }
}

/// The agent, as its own computer holds it: its key and what registration gave back.
struct Agent {
    key: TestAgentKey,
    registration_id: String,
    sender: String,
}

impl Agent {
    async fn pay(&self, api: &Api, id: &str, amount: &str, nonce: u64) -> Value {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let expiry = i64::try_from(now.as_micros()).unwrap() + 300_000_000;
        let memo = format!("invoice {nonce}");
        let fields = PaymentFields {
            sender: PartyId::new(self.sender.as_str()).unwrap(),
            provider: PartyId::new(PROVIDER).unwrap(),
            registration_id: RegistrationId::new(self.registration_id.as_str()).unwrap(),
            receiver: PartyId::new(VENDOR).unwrap(),
            amount: PositiveAmount::new(Amount::parse(amount, Decimals::DAML_DECIMAL).unwrap())
                .unwrap(),
            instrument: canton_coin(),
            fees: SignedFees::new(Vec::new()).unwrap(),
            nonce: Nonce::new(nonce).unwrap(),
            expiry: ExpiryMicros::new(expiry).unwrap(),
            memo: Memo::new(memo.as_str()).unwrap(),
        };
        let signature = self.key.sign(canonical_message(&fields).as_bytes());
        let body = json!({
            "payment_id": id,
            "rail": "canton",
            "payment": {
                "sender": self.sender,
                "provider": PROVIDER,
                "registration_id": self.registration_id,
                "receiver": VENDOR,
                "amount": amount,
                "instrument_admin": DSO,
                "instrument_id": "Amulet",
                "fees": [],
                "nonce": nonce,
                "expiry_micros": expiry,
                "memo": memo,
            },
            "signature": signature.to_der_hex(),
        });
        let request = Request::builder()
            .method("POST")
            .uri("/v1/payments")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        api.send(request).await
    }

    /// Asks until the payment is no longer pending, as the SDK's `wait` does.
    async fn wait(&self, api: &Api, id: &str) -> Value {
        for attempt in 0..500 {
            let path = format!("/v1/payments/{id}");
            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs();
            let nonce = format!("nonce-{id}-{attempt}");
            let fields =
                RequestFields::new(&self.registration_id, timestamp, &nonce, "GET", &path, b"")
                    .unwrap();
            let signature = self
                .key
                .sign(request_v1::canonical_message(&fields).as_bytes());
            let request = Request::builder()
                .uri(path.as_str())
                .header("lg-registration-id", self.registration_id.as_str())
                .header("lg-timestamp", timestamp.to_string())
                .header("lg-nonce", nonce)
                .header("lg-signature", signature.to_der_hex())
                .body(Body::empty())
                .unwrap();
            let answer = api.send(request).await;
            if answer["status"] != "pending" {
                return answer;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{id} is still pending")
    }
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn run_03_an_organisation_registers_an_agent_and_the_agent_pays_through_the_api_and_the_worker(
    pool: PgPool,
) {
    // The operator's part: the instrument, the organisation and its API key.
    let pepper = || Pepper::new(1, vec![42; 32]).unwrap();
    admin::list_instrument(&pool, "CC", &canton_coin())
        .await
        .unwrap();
    let issued = admin::create_organisation(
        &pool,
        &pepper(),
        "Research Ltd",
        "ops@research.example",
        KeyMode::Test,
    )
    .await
    .unwrap();

    // `liquid-gate-api serve` and `liquid-gate-worker`, over one ledger and one database.
    let rail = Arc::new(FakeRail::new(PROVIDER));
    let ledger = FakeAuthority::over(rail.clone());
    let settings = Settings {
        lease: Duration::from_millis(100),
        ..Settings::default()
    };
    let onboarding = || Onboarding::new(pool.clone(), ledger.clone(), pepper(), settings.clone());
    let api = Api {
        app: lg_api::app(
            onboarding(),
            Admission::new(pool.clone(), rail.clone(), Vec::new()),
        ),
        api_key: issued.api_key,
        org_key: TestOrgKey::new(3),
    };
    let payments = Arc::new(Payments::new(
        pool.clone(),
        rail.clone(),
        payments::Settings {
            lease: Duration::from_millis(100),
            recheck: Duration::from_millis(20),
            ..payments::Settings::default()
        },
    ));
    let mut worker = Worker::new(|line| eprintln!("worker: {line}"));
    worker.start(SendDue(payments.clone()), QUICK);
    worker.start(SettleDue(payments), QUICK);
    worker.start(SettleSigned(onboarding()), QUICK);
    let (stop, stopped) = oneshot::channel::<()>();
    let worker = tokio::spawn(worker.run_until(async {
        let _ = stopped.await;
    }));

    // 1. The organisation opens its account, signing with a key only it has.
    let account = api
        .organisation(
            "POST",
            "/v1/rail-accounts",
            json!({"rail": "canton", "public_key_hex": api.org_key.public_hex()}),
        )
        .await;
    api.sign(&account["signing_request"]).await;
    let account_path = format!(
        "/v1/rail-accounts/{}",
        account["rail_account_id"].as_str().unwrap()
    );
    let account = api.organisation("GET", &account_path, Value::Null).await;
    assert_eq!(account["status"], "active", "{account}");
    let sender = account["party_id"].as_str().unwrap().to_owned();
    for _ in 0..3 {
        rail.fund(&sender, &canton_coin(), db::cc(50));
    }

    // 2. It registers its agent. The answer to its signature is lost on the way, so the
    //    worker is the one that finds out the ledger accepted it.
    let key = TestAgentKey::from_index(7);
    let agent = api
        .organisation(
            "POST",
            "/v1/agents",
            json!({
                "name": "research-llm",
                "rail": "canton",
                "agent_public_key_der_hex": key.public_key().to_der_hex(),
                "budgets": [{
                    "instrument": "CC", "per_payment": "50", "daily": "500", "max_fee": "1",
                }],
                "receivers": [{"label": "vendor_a", "rail": "canton", "address": VENDOR}],
            }),
        )
        .await;
    assert_eq!(agent["status"], "pending", "{agent}");
    ledger.will(Opening::LosesTheAnswer);
    api.sign(&agent["signing_request"]).await;
    ledger.will(Opening::Allocates);
    let agent_id = agent["agent_id"].as_str().unwrap();
    let mut seen = Value::Null;
    for _ in 0..500 {
        // Read in the database, not through the API: a read there would settle it too.
        seen = sqlx::query_scalar::<_, String>("SELECT status FROM agents WHERE id::text = $1")
            .bind(agent_id)
            .fetch_one(&pool)
            .await
            .unwrap()
            .into();
        if seen == "active" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(seen, "active", "the worker settled the registration");

    // 3. The agent pays, twice: the second answer from the ledger is lost, and the
    //    payment still settles, once.
    let agent = Agent {
        key,
        registration_id: agent["registration_id"].as_str().unwrap().to_owned(),
        sender,
    };
    let first = "pay_0190b1a2-7c3d-7e4f-8a5b-6c7d8e9f0a1b";
    let answer = agent.pay(&api, first, "10", 0).await;
    assert_eq!(answer["status"], "pending");
    let settled = agent.wait(&api, first).await;
    assert_eq!(settled["status"], "settled", "{settled}");
    assert_eq!(settled["amount"], "10");

    rail.fail_next_submit(SubmitFault::UnknownAfterCommit(UnknownKind::Timeout));
    let second = "pay_0190b1a2-7c3d-7e4f-8a5b-6c7d8e9f0a1c";
    agent.pay(&api, second, "7.5", 1).await;
    assert_eq!(agent.wait(&api, second).await["status"], "settled");
    assert_eq!(rail.executed().len(), 2, "each paid once");

    stop.send(()).unwrap();
    worker.await.unwrap().unwrap();
}
