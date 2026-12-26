//! L1: the API as `liquid-gate-api serve` runs it (milestone 8): `lg_api::app` with the
//! real engines, admission and onboarding, over one fresh Postgres database
//! (`#[sqlx::test]`). The ledger is scripted (`FakeAuthority` over a `FakeRail`), and only
//! asked what the firm holds.
//!
//! The database holds the key scenario's research firm (`lg_testkit::db::world`), its
//! agent's key swapped for a test key, so payments and status requests are really signed
//! and really checked, over HTTP.
//!
//! Start the database first: `docker compose -f dev/compose.yml up -d --wait`.

#![allow(clippy::unwrap_used, missing_docs)]

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use lg_core::canton_v3::{
    ExpiryMicros, Instrument, InstrumentId as LedgerInstrumentId, Memo, Nonce, PartyId,
    PaymentFields, RegistrationId, SignedFee, SignedFees, canonical_message,
};
use lg_core::request_v1::{self, RequestFields};
use lg_core::{Amount, Decimals, PositiveAmount};
use lg_engine::admission::Admission;
use lg_engine::agent_api::FeeLeg;
use lg_engine::keys::Pepper;
use lg_engine::onboarding::{Onboarding, Settings};
use lg_store::PgPool;
use lg_testkit::{FakeAuthority, FakeRail, TestAgentKey, db};
use serde_json::{Value, json};
use tower::ServiceExt;

const DSO: &str = "DSO::1220dso";
const PROVIDER: &str = "c8-validator::1220c8";

/// The API over `pool`, and the names the firm's agent signs with.
struct Api {
    app: Router,
    key: TestAgentKey,
    registration_id: String,
    sender: String,
    vendor: String,
}

/// The firm, and the API as `serve` builds it, quoting `quote` on Canton.
async fn api(pool: &PgPool, quote: Vec<FeeLeg>) -> Api {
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
    let rail = Arc::new(FakeRail::new(PROVIDER));
    rail.register(&sender, &registration_id, &key.public_key());
    for _ in 0..2 {
        rail.fund(&sender, &canton_coin(), db::cc(50));
    }
    let organisation = Onboarding::new(
        pool.clone(),
        FakeAuthority::over(rail.clone()),
        Pepper::new(1, vec![42; 32]).unwrap(),
        Settings::default(),
    );
    let agent = Admission::new(pool.clone(), rail, quote);
    Api {
        app: lg_api::app(organisation, agent),
        key,
        registration_id,
        sender,
        vendor,
    }
}

fn canton_coin() -> Instrument {
    Instrument::new(
        PartyId::new(DSO).unwrap(),
        LedgerInstrumentId::new("Amulet").unwrap(),
        Decimals::DAML_DECIMAL,
    )
    .unwrap()
}

fn cc_fee(amount: &str) -> FeeLeg {
    FeeLeg {
        instrument_admin: DSO.to_owned(),
        instrument_id: "Amulet".to_owned(),
        amount: amount.to_owned(),
    }
}

fn now() -> std::time::Duration {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap()
}

impl Api {
    async fn send(&self, request: Request<Body>) -> (StatusCode, Value) {
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    /// `POST /v1/payments`: `amount` CC to the vendor, signing `fees` (CC amounts), valid
    /// for five minutes, as the SDK sends it.
    async fn pay(&self, id: &str, amount: &str, nonce: u64, fees: &[&str]) -> (StatusCode, Value) {
        let decimals = Decimals::DAML_DECIMAL;
        let cc = canton_coin();
        let expiry = u64::try_from(now().as_micros()).unwrap() + 300_000_000;
        let memo = format!("invoice {nonce}");
        let fields = PaymentFields {
            sender: PartyId::new(self.sender.as_str()).unwrap(),
            provider: PartyId::new(PROVIDER).unwrap(),
            registration_id: RegistrationId::new(self.registration_id.as_str()).unwrap(),
            receiver: PartyId::new(self.vendor.as_str()).unwrap(),
            amount: PositiveAmount::new(Amount::parse(amount, decimals).unwrap()).unwrap(),
            instrument: cc.clone(),
            fees: SignedFees::new(
                fees.iter()
                    .map(|fee| SignedFee {
                        instrument: cc.clone(),
                        amount: Amount::parse(fee, decimals).unwrap(),
                    })
                    .collect(),
            )
            .unwrap(),
            nonce: Nonce::new(nonce).unwrap(),
            expiry: ExpiryMicros::new(i64::try_from(expiry).unwrap()).unwrap(),
            memo: Memo::new(memo.as_str()).unwrap(),
        };
        let signature = self
            .key
            .sign(canonical_message(&fields).as_bytes())
            .to_der_hex();
        let fee_legs: Vec<Value> = fees
            .iter()
            .map(|fee| json!({"instrument_admin": DSO, "instrument_id": "Amulet", "amount": fee}))
            .collect();
        let body = json!({
            "payment_id": id,
            "rail": "canton",
            "payment": {
                "sender": self.sender,
                "provider": PROVIDER,
                "registration_id": self.registration_id,
                "receiver": self.vendor,
                "amount": amount,
                "instrument_admin": DSO,
                "instrument_id": "Amulet",
                "fees": fee_legs,
                "nonce": nonce,
                "expiry_micros": expiry,
                "memo": memo,
            },
            "signature": signature,
        });
        let request = Request::builder()
            .method("POST")
            .uri("/v1/payments")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        self.send(request).await
    }

    /// `GET /v1/payments/{id}`, signed with `lg/request/v1` under `nonce`.
    async fn status(&self, id: &str, nonce: &str) -> (StatusCode, Value) {
        let path = format!("/v1/payments/{id}");
        let timestamp = now().as_secs();
        let fields =
            RequestFields::new(&self.registration_id, timestamp, nonce, "GET", &path, b"").unwrap();
        let signature = self
            .key
            .sign(request_v1::canonical_message(&fields).as_bytes())
            .to_der_hex();
        let request = Request::builder()
            .method("GET")
            .uri(path.as_str())
            .header("lg-registration-id", self.registration_id.as_str())
            .header("lg-timestamp", timestamp.to_string())
            .header("lg-nonce", nonce)
            .header("lg-signature", signature)
            .body(Body::empty())
            .unwrap();
        self.send(request).await
    }

    async fn get(&self, uri: &str) -> (StatusCode, Value) {
        self.send(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
    }
}

const PAYMENT: &str = "pay_0190b1a2-7c3d-7e4f-8a5b-6c7d8e9f0a1b";
const UNSEEN: &str = "pay_0190b1a2-7c3d-7e4f-8a5b-6c7d8e9f0a1c";

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn run_02_the_api_serves_the_agents_routes_beside_the_organisations_over_one_database(
    pool: PgPool,
) {
    let api = api(&pool, Vec::new()).await;

    assert_eq!(api.get("/healthz").await.0, StatusCode::OK);
    // The organisation's routes are there: without an API key, nothing passes.
    let open = Request::builder()
        .method("POST")
        .uri("/v1/rail-accounts")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"rail": "canton", "public_key_hex": "00"}).to_string(),
        ))
        .unwrap();
    assert_eq!(api.send(open).await.0, StatusCode::UNAUTHORIZED);

    // The agent's: a real payment, admitted by the real engine.
    let (status, body) = api.pay(PAYMENT, "10", 0, &[]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"payment_id": PAYMENT, "status": "pending", "next_nonce": 1})
    );

    // Its status, asked with a signed request; the same request again is refused.
    let (status, body) = api.status(PAYMENT, "nonce-serve-000001").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "payment_id": PAYMENT,
            "status": "pending",
            "receiver": api.vendor,
            "amount": "10",
            "memo": "invoice 0",
        })
    );
    assert_eq!(
        api.status(PAYMENT, "nonce-serve-000001").await.0,
        StatusCode::UNAUTHORIZED
    );
    let (status, body) = api.status(UNSEEN, "nonce-serve-000002").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["reason"], "not_received");
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn fee_02_the_quote_is_the_configured_legs_and_admission_checks_the_same_quote(pool: PgPool) {
    // No fee configured: none quoted.
    let without = api(&pool, Vec::new()).await;
    assert_eq!(
        without.get("/v1/fees?rail=canton").await,
        (StatusCode::OK, json!({"rail": "canton", "fees": []}))
    );

    // A fee configured: quoted as it was set.
    let with = api(&pool, vec![cc_fee("0.1")]).await;
    assert_eq!(
        with.get("/v1/fees?rail=canton").await,
        (
            StatusCode::OK,
            json!({"rail": "canton", "fees": [
                {"instrument_admin": DSO, "instrument_id": "Amulet", "amount": "0.1"}
            ]})
        )
    );

    // A payment signing the quote is admitted; one signing no fee is refused.
    let (status, body) = with.pay(PAYMENT, "10", 0, &["0.1"]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = with.pay(UNSEEN, "10", 1, &[]).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["reason"], "fee_changed");
}
