//! The organisation's routes against a fake engine (level L0: no network, no database).
//! These pin who may call (AUT-01) and send every worked case for these routes in
//! spec/api.openapi.json through them (API-11).

#![allow(clippy::unwrap_used, missing_docs)]

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use lg_engine::organisation_api::{
    AccountStatus, AgentStatus, AgentView, BudgetView, Caller, OpenAccount, OrgError,
    OrganisationApi, Purpose, RailAccountView, ReceiverView, RegisterAgent, RequestStatus, Role,
    SigningContent, SigningRequestView,
};
use serde_json::{Value, json};
use tower::ServiceExt;

/// The HTTP API's one home.
const OPENAPI: &str = include_str!("../../../spec/api.openapi.json");

/// The bearer tokens the fake knows: an API key (an owner), and two people.
const API_KEY: &str = "lg_live_0000000000000000000000000000000000000000000000000000000000000000";
const OWNER_TOKEN: &str = "eyJ.owner";
const MEMBER_TOKEN: &str = "eyJ.member";

/// What the fake's use cases answer.
#[derive(Clone)]
enum Answer {
    Account(RailAccountView),
    Request(SigningRequestView),
    Agent(AgentView),
    Agents(Vec<AgentView>),
    Budgets(Vec<BudgetView>),
    Receivers(Vec<ReceiverView>),
    Fails(OrgError),
}

/// Knows three tokens, answers every use case with `answer`, and counts use-case calls.
#[derive(Clone)]
struct FakeEngine {
    calls: Arc<AtomicUsize>,
    answer: Answer,
}

impl FakeEngine {
    fn answering(answer: Answer) -> FakeEngine {
        FakeEngine {
            calls: Arc::new(AtomicUsize::new(0)),
            answer,
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    /// Counts the call, and answers with what `read` finds in the fake's answer.
    fn answer<T>(&self, read: impl FnOnce(Answer) -> Option<T>) -> Result<T, OrgError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        match self.answer.clone() {
            Answer::Fails(error) => Err(error),
            other => read(other).ok_or_else(|| OrgError::Internal("asked for another".to_owned())),
        }
    }

    fn account(&self) -> Result<RailAccountView, OrgError> {
        self.answer(|answer| match answer {
            Answer::Account(account) => Some(account),
            _ => None,
        })
    }

    fn request(&self) -> Result<SigningRequestView, OrgError> {
        self.answer(|answer| match answer {
            Answer::Request(request) => Some(request),
            _ => None,
        })
    }

    fn one_agent(&self) -> Result<AgentView, OrgError> {
        self.answer(|answer| match answer {
            Answer::Agent(agent) => Some(agent),
            _ => None,
        })
    }
}

impl OrganisationApi for FakeEngine {
    fn authenticate(&self, bearer: &str) -> impl Future<Output = Result<Caller, OrgError>> + Send {
        let role = match bearer {
            API_KEY | OWNER_TOKEN => Some(Role::Owner),
            MEMBER_TOKEN => Some(Role::Member),
            _ => None,
        };
        let caller = role
            .map(|role| Caller {
                organisation_id: "0190b1a2-0000-7000-8000-00000000000a".to_owned(),
                role,
            })
            .ok_or(OrgError::Unauthenticated);
        async move { caller }
    }

    fn open_account(
        &self,
        _caller: &Caller,
        _request: OpenAccount,
    ) -> impl Future<Output = Result<RailAccountView, OrgError>> + Send {
        let answer = self.account();
        async move { answer }
    }

    fn rail_account(
        &self,
        _caller: &Caller,
        _rail_account_id: &str,
    ) -> impl Future<Output = Result<RailAccountView, OrgError>> + Send {
        let answer = self.account();
        async move { answer }
    }

    fn signing_request(
        &self,
        _caller: &Caller,
        _signing_request_id: &str,
    ) -> impl Future<Output = Result<SigningRequestView, OrgError>> + Send {
        let answer = self.request();
        async move { answer }
    }

    fn sign(
        &self,
        _caller: &Caller,
        _signing_request_id: &str,
        _signature_hex: &str,
    ) -> impl Future<Output = Result<SigningRequestView, OrgError>> + Send {
        let answer = self.request();
        async move { answer }
    }

    fn accept_deposits(
        &self,
        _caller: &Caller,
        _rail_account_id: &str,
    ) -> impl Future<Output = Result<SigningRequestView, OrgError>> + Send {
        let answer = self.request();
        async move { answer }
    }

    fn register_agent(
        &self,
        _caller: &Caller,
        _request: RegisterAgent,
    ) -> impl Future<Output = Result<AgentView, OrgError>> + Send {
        let answer = self.one_agent();
        async move { answer }
    }

    fn agents(
        &self,
        _caller: &Caller,
    ) -> impl Future<Output = Result<Vec<AgentView>, OrgError>> + Send {
        let answer = self.answer(|answer| match answer {
            Answer::Agents(agents) => Some(agents),
            _ => None,
        });
        async move { answer }
    }

    fn agent(
        &self,
        _caller: &Caller,
        _agent_id: &str,
    ) -> impl Future<Output = Result<AgentView, OrgError>> + Send {
        let answer = self.one_agent();
        async move { answer }
    }

    fn revoke_agent(
        &self,
        _caller: &Caller,
        _agent_id: &str,
    ) -> impl Future<Output = Result<AgentView, OrgError>> + Send {
        let answer = self.one_agent();
        async move { answer }
    }

    fn budgets(
        &self,
        _caller: &Caller,
        _agent_id: &str,
    ) -> impl Future<Output = Result<Vec<BudgetView>, OrgError>> + Send {
        let answer = self.answer(|answer| match answer {
            Answer::Budgets(budgets) => Some(budgets),
            _ => None,
        });
        async move { answer }
    }

    fn receivers(
        &self,
        _caller: &Caller,
    ) -> impl Future<Output = Result<Vec<ReceiverView>, OrgError>> + Send {
        let answer = self.answer(|answer| match answer {
            Answer::Receivers(receivers) => Some(receivers),
            _ => None,
        });
        async move { answer }
    }
}

async fn send(engine: &FakeEngine, request: Request<Body>) -> (StatusCode, Value) {
    let response = lg_api::organisation_router(engine.clone())
        .oneshot(request)
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, body)
}

fn text(json: &Value, field: &str) -> String {
    json[field].as_str().unwrap().to_owned()
}

fn optional(json: &Value, field: &str) -> Option<String> {
    json[field].as_str().map(str::to_owned)
}

/// A signing request, read back from its JSON.
fn request_from(json: &Value) -> SigningRequestView {
    let content = match json["topology_transactions_b64"].as_array() {
        Some(items) => SigningContent::Topology {
            transactions_b64: items
                .iter()
                .map(|i| i.as_str().unwrap().to_owned())
                .collect(),
        },
        None => SigningContent::PreparedTransaction {
            prepared_transaction_b64: text(json, "prepared_transaction_b64"),
            hashing_scheme_version: text(json, "hashing_scheme_version"),
        },
    };
    let purpose = [
        Purpose::OpenAccount,
        Purpose::AcceptDeposits,
        Purpose::RegisterAgent,
        Purpose::RevokeAgent,
    ]
    .into_iter()
    .find(|p| json["purpose"] == p.as_str())
    .unwrap();
    let status = [
        RequestStatus::AwaitingSignature,
        RequestStatus::Expired,
        RequestStatus::Submitted,
        RequestStatus::Confirmed,
        RequestStatus::Failed,
    ]
    .into_iter()
    .find(|s| json["status"] == s.as_str())
    .unwrap();
    SigningRequestView {
        signing_request_id: text(json, "signing_request_id"),
        purpose,
        status,
        rail_account_id: text(json, "rail_account_id"),
        party_id: text(json, "party_id"),
        agent_id: optional(json, "agent_id"),
        summary: text(json, "summary"),
        hash_hex: text(json, "hash_hex"),
        content,
        expires_at: text(json, "expires_at"),
        failure: optional(json, "failure"),
    }
}

/// An account, read back from its JSON.
fn account_from(json: &Value) -> RailAccountView {
    let status = [
        AccountStatus::Pending,
        AccountStatus::Active,
        AccountStatus::Failed,
    ]
    .into_iter()
    .find(|s| json["status"] == s.as_str())
    .unwrap();
    RailAccountView {
        rail_account_id: text(json, "rail_account_id"),
        rail: text(json, "rail"),
        party_id: optional(json, "party_id"),
        status,
        accepts_deposits: json["accepts_deposits"].as_bool().unwrap(),
        signing_request: json.get("signing_request").map(request_from),
    }
}

/// An agent, read back from its JSON.
fn agent_from(json: &Value) -> AgentView {
    let status = [
        AgentStatus::Pending,
        AgentStatus::Active,
        AgentStatus::Revoked,
    ]
    .into_iter()
    .find(|s| json["status"] == s.as_str())
    .unwrap();
    AgentView {
        agent_id: text(json, "agent_id"),
        name: text(json, "name"),
        rail: text(json, "rail"),
        status,
        registration_id: text(json, "registration_id"),
        signing_request: json.get("signing_request").map(request_from),
    }
}

/// Every item of a list body, read by `read`.
fn list<T>(json: &Value, field: &str, read: impl Fn(&Value) -> T) -> Vec<T> {
    json[field].as_array().unwrap().iter().map(read).collect()
}

/// The engine's failure behind an error body's code.
fn failure_from(code: &str) -> OrgError {
    match code {
        "unauthenticated" => OrgError::Unauthenticated,
        "forbidden" => OrgError::Forbidden,
        "not_found" => OrgError::NotFound,
        "conflict" => OrgError::Conflict("conflict".to_owned()),
        "invalid_request" => OrgError::Invalid("invalid".to_owned()),
        "unavailable" => OrgError::Unavailable("away".to_owned()),
        _ => OrgError::Internal("bug".to_owned()),
    }
}

/// A fake that answers what the case expects, so the case tests the route's own work:
/// parsing, the bearer token, the status code and the JSON.
fn fake_for(path: &str, expected: &Value) -> FakeEngine {
    let body = &expected["body"];
    let answer = if let Some(code) = body["error"].as_str() {
        Answer::Fails(failure_from(code))
    } else {
        match path {
            "/v1/rail-accounts" | "/v1/rail-accounts/{rail_account_id}" => {
                Answer::Account(account_from(body))
            }
            "/v1/agents" if body["agents"].is_array() => {
                Answer::Agents(list(body, "agents", agent_from))
            }
            "/v1/agents" | "/v1/agents/{agent_id}" | "/v1/agents/{agent_id}/revoke" => {
                Answer::Agent(agent_from(body))
            }
            "/v1/agents/{agent_id}/budgets" => {
                Answer::Budgets(list(body, "budgets", |budget| BudgetView {
                    instrument: text(budget, "instrument"),
                    per_payment: text(budget, "per_payment"),
                    daily: text(budget, "daily"),
                    max_fee: text(budget, "max_fee"),
                    used_last_24h: text(budget, "used_last_24h"),
                    left_now: text(budget, "left_now"),
                }))
            }
            "/v1/receivers" => {
                Answer::Receivers(list(body, "receivers", |receiver| ReceiverView {
                    label: text(receiver, "label"),
                    rail: text(receiver, "rail"),
                    address: text(receiver, "address"),
                }))
            }
            _ => Answer::Request(request_from(body)),
        }
    };
    FakeEngine::answering(answer)
}

/// The token for the case's `caller`. A case the runner can't read names itself.
fn bearer(name: &str, request: &Value) -> &'static str {
    let caller = &request["caller"];
    match (caller["kind"].as_str(), caller["role"].as_str()) {
        (Some("api_key"), _) => API_KEY,
        (Some("person"), Some("owner")) => OWNER_TOKEN,
        (Some("person"), Some("member")) => MEMBER_TOKEN,
        _ => panic!("{name}: no caller the runner knows in its request: {request}"),
    }
}

#[tokio::test]
async fn api_11_every_worked_case_for_the_organisation_routes_runs_through_them() {
    let spec: Value = serde_json::from_str(OPENAPI).unwrap();
    let mut ran = 0;
    for (path, methods) in spec["paths"].as_object().unwrap() {
        for (method, operation) in methods.as_object().unwrap() {
            // Only the organisation's routes: they take a key.
            if operation["security"]
                .as_array()
                .is_none_or(|s| s.is_empty())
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
                let mut builder = Request::builder()
                    .method(method.to_uppercase().as_str())
                    .uri(uri)
                    .header(
                        "authorization",
                        format!("Bearer {}", bearer(&name, request)),
                    );
                let body = match request.get("body") {
                    Some(body) => {
                        builder = builder.header("content-type", "application/json");
                        Body::from(body.to_string())
                    }
                    None => Body::empty(),
                };

                let engine = fake_for(path, expected);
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
    assert!(ran >= 20, "the organisation's worked cases ran: {ran}");
}

fn open_request(token: Option<&str>, body: Value) -> Request<Body> {
    let mut builder = Request::builder()
        .method("POST")
        .uri("/v1/rail-accounts")
        .header("content-type", "application/json");
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    builder.body(Body::from(body.to_string())).unwrap()
}

#[tokio::test]
async fn aut_01_without_a_valid_key_nothing_reaches_a_use_case() {
    let body = json!({"rail": "canton", "public_key_hex": "3b".repeat(32)});
    for token in [None, Some(""), Some("lg_live_wrong"), Some("Basic abc")] {
        let engine = FakeEngine::answering(Answer::Fails(OrgError::Internal("reached".into())));
        let (status, answer) = send(&engine, open_request(token, body.clone())).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{token:?}");
        assert_eq!(answer["error"], "unauthenticated");
        assert_eq!(engine.calls(), 0, "{token:?}: the use case was asked");
    }
}

#[tokio::test]
async fn aut_01_a_malformed_body_is_400_and_never_reaches_a_use_case() {
    for body in [
        json!({"rail": 1}),
        json!({"rail": "canton"}),
        json!({"rail": "canton", "public_key_hex": "ab", "extra": true}),
    ] {
        let engine = FakeEngine::answering(Answer::Fails(OrgError::Internal("reached".into())));
        let (status, answer) = send(&engine, open_request(Some(API_KEY), body.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(answer["error"], "invalid_request");
        assert_eq!(engine.calls(), 0, "{body}");
    }
}

#[tokio::test]
async fn aut_01_every_engine_failure_has_its_status_and_internals_never_show() {
    let cases = [
        (OrgError::Forbidden, StatusCode::FORBIDDEN, "forbidden"),
        (OrgError::NotFound, StatusCode::NOT_FOUND, "not_found"),
        (
            OrgError::Conflict("one live account".into()),
            StatusCode::CONFLICT,
            "conflict",
        ),
        (
            OrgError::Invalid("bad key".into()),
            StatusCode::BAD_REQUEST,
            "invalid_request",
        ),
        (
            OrgError::Unavailable("db away".into()),
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
        ),
        (
            OrgError::Internal("SECRET detail".into()),
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
        ),
    ];
    for (error, status, code) in cases {
        let engine = FakeEngine::answering(Answer::Fails(error));
        let request = Request::builder()
            .uri("/v1/signing-requests/0190b1a2-0000-7000-8000-0000000000d1")
            .header("authorization", format!("Bearer {MEMBER_TOKEN}"))
            .body(Body::empty())
            .unwrap();
        let (got, body) = send(&engine, request).await;
        assert_eq!((got, body["error"].as_str()), (status, Some(code)));
        assert!(!body.to_string().contains("SECRET"));
    }
}
