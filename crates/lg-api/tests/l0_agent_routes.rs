//! The agent's routes against a fake engine (level L0: no network, no database). These
//! pin the wire shapes and the status codes the SDK relies on (API-07..09), and send
//! every worked case in spec/api.openapi.json through the real routes (API-11).

#![allow(clippy::unwrap_used, missing_docs)]

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use lg_core::{PaymentId, PaymentStatus, Reason};
use lg_engine::agent_api::{
    AgentApi, AgentRequest, EngineError, FeeLeg, PaymentAnswer, PaymentDetails, SubmittedPayment,
};
use serde_json::{Value, json};
use tower::ServiceExt;

const PAYMENT_ID: &str = "pay_0190b1a2-7c3d-7e4f-8a5b-6c7d8e9f0a1b";

/// The HTTP API's one home.
const OPENAPI: &str = include_str!("../../../spec/api.openapi.json");

/// Answers every payment question with `answer`, quotes `fees` on Canton, and counts
/// the calls it gets.
#[derive(Clone)]
struct FakeEngine {
    calls: Arc<AtomicUsize>,
    answer: Result<PaymentAnswer, EngineError>,
    fees: Vec<FeeLeg>,
    last_payment: Arc<std::sync::Mutex<Option<SubmittedPayment>>>,
}

impl FakeEngine {
    fn answering(answer: Result<PaymentAnswer, EngineError>) -> FakeEngine {
        FakeEngine {
            calls: Arc::new(AtomicUsize::new(0)),
            answer,
            fees: vec![FeeLeg {
                instrument_admin: "DSO::1220dso".to_owned(),
                instrument_id: "Amulet".to_owned(),
                amount: "0.1".to_owned(),
            }],
            last_payment: Arc::new(std::sync::Mutex::new(None)),
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl AgentApi for FakeEngine {
    fn fee_quote(
        &self,
        rail: &str,
    ) -> impl Future<Output = Result<Vec<FeeLeg>, EngineError>> + Send {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let legs = if rail == "canton" {
            self.fees.clone()
        } else {
            Vec::new()
        };
        async move { Ok(legs) }
    }

    fn submit_payment(
        &self,
        payment: SubmittedPayment,
    ) -> impl Future<Output = Result<PaymentAnswer, EngineError>> + Send {
        self.calls.fetch_add(1, Ordering::SeqCst);
        *self.last_payment.lock().unwrap() = Some(payment);
        let answer = self.answer.clone();
        async move { answer }
    }

    fn payment_status(
        &self,
        _caller: AgentRequest,
        _payment_id: PaymentId,
    ) -> impl Future<Output = Result<PaymentAnswer, EngineError>> + Send {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let answer = self.answer.clone();
        async move { answer }
    }
}

fn answer(status: PaymentStatus, reason: Option<Reason>, next_nonce: Option<u64>) -> PaymentAnswer {
    PaymentAnswer {
        status,
        reason,
        next_nonce,
        details: None,
    }
}

fn payment_json() -> Value {
    json!({
        "payment_id": PAYMENT_ID,
        "rail": "canton",
        "signature": "3044022001",
        "payment": {
            "sender": "org::1220aa",
            "provider": "c8-validator::1220c8",
            "registration_id": "reg-1",
            "receiver": "vendor::1220bb",
            "amount": "12.5",
            "instrument_admin": "DSO::1220dso",
            "instrument_id": "Amulet",
            "fees": [],
            "nonce": 7,
            "expiry_micros": 1_900_000_000_000_000u64,
            "memo": "invoice 42"
        }
    })
}

async fn send(engine: &FakeEngine, request: Request<Body>) -> (StatusCode, Value) {
    let response = lg_api::router(engine.clone())
        .oneshot(request)
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

fn post_payment(body: &Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri("/v1/payments")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn get_status(signed: bool) -> Request<Body> {
    let mut request = Request::builder()
        .method("GET")
        .uri(format!("/v1/payments/{PAYMENT_ID}"));
    if signed {
        request = request
            .header("lg-registration-id", "reg-1")
            .header("lg-timestamp", "1900000000")
            .header("lg-nonce", "n-1")
            .header("lg-signature", "3044022001");
    }
    request.body(Body::empty()).unwrap()
}

#[tokio::test]
async fn api_07_fees_answer_the_quote_and_a_missing_rail_is_invalid() {
    let engine = FakeEngine::answering(Ok(answer(PaymentStatus::Pending, None, None)));

    let request = Request::builder()
        .uri("/v1/fees?rail=canton")
        .body(Body::empty())
        .unwrap();
    let (status, body) = send(&engine, request).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({"rail": "canton", "fees": [
            {"instrument_admin": "DSO::1220dso", "instrument_id": "Amulet", "amount": "0.1"}
        ]})
    );

    let request = Request::builder()
        .uri("/v1/fees")
        .body(Body::empty())
        .unwrap();
    let (status, body) = send(&engine, request).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "invalid_request");
    assert_eq!(
        engine.calls(),
        1,
        "the malformed query never reached the engine"
    );
}

#[tokio::test]
async fn api_08_a_payment_is_accepted_or_refused_and_a_malformed_one_never_reaches_the_engine() {
    // Accepted: 200, pending, with the next nonce; the engine got every signed field.
    let engine = FakeEngine::answering(Ok(answer(PaymentStatus::Pending, None, Some(8))));
    let (status, body) = send(&engine, post_payment(&payment_json())).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({"payment_id": PAYMENT_ID, "status": "pending", "next_nonce": 8})
    );
    let delivered = engine.last_payment.lock().unwrap().clone().unwrap();
    assert_eq!(delivered.payment_id.as_str(), PAYMENT_ID);
    assert_eq!(
        (delivered.payment.nonce, delivered.payment.memo.as_str()),
        (7, "invoice 42")
    );

    // Refused: 422, with the reason and the nonce to sign next.
    let engine = FakeEngine::answering(Ok(answer(
        PaymentStatus::Refused,
        Some(Reason::OverDailyLimit),
        Some(7),
    )));
    let (status, body) = send(&engine, post_payment(&payment_json())).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        body,
        json!({"payment_id": PAYMENT_ID, "status": "refused", "reason": "over_daily_limit", "next_nonce": 7})
    );

    // Malformed: 400 invalid_request, and the engine is never asked.
    let engine = FakeEngine::answering(Ok(answer(PaymentStatus::Pending, None, None)));
    let mut bad_id = payment_json();
    bad_id["payment_id"] = json!("0190b1a2-7c3d-7e4f-8a5b-6c7d8e9f0a1b");
    let mut unknown_field = payment_json();
    unknown_field["payment"]["receiver_name"] = json!("vendor_a");
    let mut missing_field = payment_json();
    missing_field["payment"]
        .as_object_mut()
        .unwrap()
        .remove("memo");
    for body in [bad_id, unknown_field, missing_field] {
        let (status, reply) = send(&engine, post_payment(&body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(reply["error"], "invalid_request");
    }
    assert_eq!(engine.calls(), 0);
}

#[tokio::test]
async fn api_09_a_status_needs_the_agents_signature_and_maps_every_answer() {
    // Without the lg- headers: 401, and the engine is never asked.
    let engine = FakeEngine::answering(Ok(answer(PaymentStatus::Pending, None, None)));
    let (status, body) = send(&engine, get_status(false)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], "unauthenticated");
    assert_eq!(engine.calls(), 0);

    // Settled: 200 with what was paid.
    let settled = PaymentAnswer {
        status: PaymentStatus::Settled,
        reason: None,
        next_nonce: None,
        details: Some(PaymentDetails {
            receiver: "vendor::1220bb".to_owned(),
            amount: "12.5".to_owned(),
            memo: "invoice 42".to_owned(),
        }),
    };
    let engine = FakeEngine::answering(Ok(settled));
    let (status, body) = send(&engine, get_status(true)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({"payment_id": PAYMENT_ID, "status": "settled",
               "receiver": "vendor::1220bb", "amount": "12.5", "memo": "invoice 42"})
    );

    // Never seen: 404 not_received. Failed: 200 with its reason.
    let cases = [
        (
            answer(PaymentStatus::Refused, Some(Reason::NotReceived), None),
            StatusCode::NOT_FOUND,
        ),
        (
            answer(PaymentStatus::Failed, Some(Reason::Expired), None),
            StatusCode::OK,
        ),
    ];
    for (reply, expected) in cases {
        let engine = FakeEngine::answering(Ok(reply.clone()));
        let (status, body) = send(&engine, get_status(true)).await;
        assert_eq!(status, expected, "{reply:?}");
        assert_eq!(body["reason"], reply.reason.unwrap().code());
    }

    // The engine can't answer: 401, 503 (retry), 500 (a bug, no internals shown).
    let failures = [
        (
            EngineError::Unauthenticated,
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
        ),
        (
            EngineError::Unavailable("db".to_owned()),
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
        ),
        (
            EngineError::Internal("secret detail".to_owned()),
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
        ),
    ];
    for (error, expected, code) in failures {
        let engine = FakeEngine::answering(Err(error));
        let (status, body) = send(&engine, get_status(true)).await;
        assert_eq!((status, body["error"].as_str()), (expected, Some(code)));
        assert!(!body.to_string().contains("secret detail"));
    }
}

/// A fake that gives exactly the answer a worked case's response describes, so the test
/// checks how the routes carry it: status code and body.
fn fake_for(expected: &Value) -> FakeEngine {
    let text = |key: &str| expected[key].as_str().map(str::to_owned);
    let answer = match (expected["error"].as_str(), expected["status"].as_str()) {
        (Some("unavailable"), _) => Err(EngineError::Unavailable("down".to_owned())),
        (Some("unauthenticated"), _) => Err(EngineError::Unauthenticated),
        (Some(_), _) => Err(EngineError::Internal("not reached".to_owned())),
        (None, Some(status)) => Ok(PaymentAnswer {
            status: PaymentStatus::ALL
                .into_iter()
                .find(|s| s.as_str() == status)
                .unwrap(),
            reason: expected["reason"]
                .as_str()
                .map(|code| Reason::from_code(code).unwrap()),
            next_nonce: expected["next_nonce"].as_u64(),
            details: text("receiver").map(|receiver| PaymentDetails {
                receiver,
                amount: text("amount").unwrap(),
                memo: text("memo").unwrap(),
            }),
        }),
        (None, None) => Ok(answer(PaymentStatus::Pending, None, None)),
    };
    let mut engine = FakeEngine::answering(answer);
    if let Some(legs) = expected["fees"].as_array() {
        engine.fees = legs
            .iter()
            .map(|leg| FeeLeg {
                instrument_admin: leg["instrument_admin"].as_str().unwrap().to_owned(),
                instrument_id: leg["instrument_id"].as_str().unwrap().to_owned(),
                amount: leg["amount"].as_str().unwrap().to_owned(),
            })
            .collect();
    }
    engine
}

#[tokio::test]
async fn api_11_every_worked_case_in_the_openapi_spec_runs_through_the_real_routes() {
    let spec: Value = serde_json::from_str(OPENAPI).unwrap();
    let mut ran = 0;
    for (path, methods) in spec["paths"].as_object().unwrap() {
        for (method, operation) in methods.as_object().unwrap() {
            // The organisation's routes take a key: l0_organisation_routes.rs runs theirs.
            if operation["security"]
                .as_array()
                .is_some_and(|s| !s.is_empty())
            {
                continue;
            }
            for case in operation["x-cases"].as_array().into_iter().flatten() {
                let name = format!("{} {path}: {}", method.to_uppercase(), case["name"]);
                let request = &case["request"];
                let expected = &case["response"];

                let mut uri = path.clone();
                for (key, value) in request["path_params"].as_object().into_iter().flatten() {
                    uri = uri.replace(&format!("{{{key}}}"), value.as_str().unwrap());
                }
                if let Some(query) = request["query"].as_str() {
                    uri = format!("{uri}?{query}");
                }
                let mut builder = Request::builder()
                    .method(method.to_uppercase().as_str())
                    .uri(uri);
                for (key, value) in request["headers"].as_object().into_iter().flatten() {
                    builder = builder.header(key.as_str(), value.as_str().unwrap());
                }
                let body = match request.get("body") {
                    Some(body) => {
                        builder = builder.header("content-type", "application/json");
                        Body::from(body.to_string())
                    }
                    None => Body::empty(),
                };

                let engine = fake_for(&expected["body"]);
                let (status, body) = send(&engine, builder.body(body).unwrap()).await;
                assert_eq!(
                    status.as_u16(),
                    expected["status"].as_u64().unwrap() as u16,
                    "{name}"
                );
                if expected["body"]["error"].is_string() {
                    // An error's detail is prose for people; its code is the contract.
                    assert_eq!(body["error"], expected["body"]["error"], "{name}");
                } else {
                    assert_eq!(body, expected["body"], "{name}");
                }
                ran += 1;
            }
        }
    }
    assert!(ran >= 10, "the spec's worked cases ran: {ran}");
}
