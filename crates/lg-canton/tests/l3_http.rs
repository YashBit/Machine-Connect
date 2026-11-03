//! The real HTTP stack against a mock participant and a mock Keycloak (level L3): the
//! `reqwest` transport, the error mapping and the token cache, wired as production
//! wires them. The logic itself is tested at L0 in each module.

#![allow(clippy::unwrap_used, missing_docs)]

use std::time::Duration;

use lg_canton::{
    Client, ClientCredentials, HttpTransport, JitterSleeper, Request, StaticToken, Timeouts,
    TokenCache,
};
use lg_rail::{Call, RejectionKind, RetryPolicy, UnknownKind};
use serde_json::json;
use wiremock::matchers::{body_json, body_string_contains, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Three attempts with millisecond waits, so retries don't slow the tests down.
fn quick_retries() -> RetryPolicy {
    RetryPolicy::new(3, Duration::from_millis(1), Duration::from_millis(5)).unwrap()
}

fn client_with_token(url: &str) -> Client<HttpTransport, StaticToken, JitterSleeper> {
    let transport = HttpTransport::new(url, Timeouts::DEFAULT).unwrap();
    Client::new(transport, StaticToken::new("tok-static"), JitterSleeper)
}

async fn received(server: &MockServer) -> usize {
    server.received_requests().await.unwrap().len()
}

fn canton_error(code: &str, cause: &str) -> serde_json::Value {
    json!({"code": code, "cause": cause, "context": {}, "errorCategory": 0})
}

#[tokio::test]
async fn net_01_a_call_reaches_the_participant_with_token_query_and_body() {
    let ledger = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/commands/submit-and-wait"))
        .and(header("authorization", "Bearer tok-static"))
        .and(header("content-type", "application/json"))
        .and(header("x-trace", "abc"))
        .and(query_param("q", "test"))
        .and(body_json(json!({"amount": 100})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"updateId": "u1"})))
        .expect(1)
        .mount(&ledger)
        .await;
    let request = Request::post("/v2/commands/submit-and-wait", json!({"amount": 100}))
        .with_query("q", "test")
        .with_header("X-Trace", "abc");
    let answer = client_with_token(&ledger.uri())
        .json(&request, Call::deduplicated_write(), &RetryPolicy::ONCE)
        .await
        .unwrap();
    assert_eq!(answer, json!({"updateId": "u1"}));
}

#[tokio::test]
async fn net_02_a_server_error_is_retried_over_http() {
    let ledger = MockServer::start().await;
    Mock::given(path("/v2/version"))
        .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
        .up_to_n_times(1)
        .mount(&ledger)
        .await;
    Mock::given(path("/v2/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"version": "3.4.8"})))
        .mount(&ledger)
        .await;
    let answer = client_with_token(&ledger.uri())
        .json(&Request::get("/v2/version"), Call::read(), &quick_retries())
        .await
        .unwrap();
    assert_eq!(answer["version"], "3.4.8");
    assert_eq!(received(&ledger).await, 2);
}

#[tokio::test]
async fn net_03_cantons_error_bodies_map_end_to_end() {
    // A busy ledger committed nothing: retried, even for a write.
    let ledger = MockServer::start().await;
    let busy = canton_error("FAILED_PRECONDITION", "SEQUENCER_BACKPRESSURE(x): busy");
    Mock::given(path("/v2/commands/submit-and-wait"))
        .respond_with(ResponseTemplate::new(400).set_body_json(busy))
        .up_to_n_times(1)
        .mount(&ledger)
        .await;
    Mock::given(path("/v2/commands/submit-and-wait"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"updateId": "u1"})))
        .mount(&ledger)
        .await;
    let request = Request::post("/v2/commands/submit-and-wait", json!({}));
    let client = client_with_token(&ledger.uri());
    let write = Call::undeduplicated_write();
    assert!(client.send(&request, write, &quick_retries()).await.is_ok());
    assert_eq!(received(&ledger).await, 2);

    // Canton's UNAVAILABLE: unknown, and not retried.
    let ledger = MockServer::start().await;
    let down = canton_error("UNAVAILABLE", "shutting down");
    Mock::given(path("/v2/version"))
        .respond_with(ResponseTemplate::new(503).set_body_json(down))
        .mount(&ledger)
        .await;
    let error = client_with_token(&ledger.uri())
        .send(&Request::get("/v2/version"), Call::read(), &quick_retries())
        .await
        .unwrap_err();
    assert_eq!(error.unknown_kind(), Some(UnknownKind::Unavailable));
    assert_eq!(received(&ledger).await, 1);
}

#[tokio::test]
async fn net_04_a_slow_participant_is_a_timeout() {
    let ledger = MockServer::start().await;
    Mock::given(path("/v2/version"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_millis(500)))
        .mount(&ledger)
        .await;
    let request = Request::get("/v2/version").with_timeout(Duration::from_millis(100));
    let error = client_with_token(&ledger.uri())
        .send(&request, Call::read(), &RetryPolicy::ONCE)
        .await
        .unwrap_err();
    assert_eq!(error.unknown_kind(), Some(UnknownKind::Timeout));
}

#[tokio::test]
async fn net_05_nothing_listening_is_a_lost_connection() {
    // Reserve a free port, then close it: nothing listens there.
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let error = client_with_token(&format!("http://127.0.0.1:{port}"))
        .send(
            &Request::get("/v2/version"),
            Call::read(),
            &RetryPolicy::ONCE,
        )
        .await
        .unwrap_err();
    assert_eq!(error.unknown_kind(), Some(UnknownKind::ConnectionLost));
}

#[tokio::test]
async fn net_06_a_request_that_cant_be_built_is_never_sent() {
    let ledger = MockServer::start().await;
    let request = Request::get("/v2/version").with_header("bad header name", "x");
    let error = client_with_token(&ledger.uri())
        .send(
            &request,
            Call::undeduplicated_write(),
            &RetryPolicy::DEFAULT,
        )
        .await
        .unwrap_err();
    assert_eq!(error.rejection_kind(), Some(RejectionKind::InvalidRequest));
    assert_eq!(received(&ledger).await, 0);
}

#[tokio::test]
async fn net_07_a_keycloak_token_is_fetched_once_reused_and_refreshed_after_a_401() {
    const TOKEN_PATH: &str = "/realms/lg/protocol/openid-connect/token";
    let keycloak = MockServer::start().await;
    for (n, token) in [(1, "kc-1"), (2, "kc-2")] {
        Mock::given(method("POST"))
            .and(path(TOKEN_PATH))
            .and(header("content-type", "application/x-www-form-urlencoded"))
            .and(body_string_contains("grant_type=client_credentials"))
            .and(body_string_contains("client_id=liquid-gate"))
            .and(body_string_contains("client_secret=s3cret"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"access_token": token, "expires_in": 300})),
            )
            .up_to_n_times(1)
            .with_priority(n)
            .mount(&keycloak)
            .await;
    }
    let ledger = MockServer::start().await;
    // The first token works twice, then the participant refuses it once.
    Mock::given(path("/v2/version"))
        .and(header("authorization", "Bearer kc-1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"version": "3.4.8"})))
        .up_to_n_times(2)
        .mount(&ledger)
        .await;
    Mock::given(path("/v2/version"))
        .and(header("authorization", "Bearer kc-1"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&ledger)
        .await;
    Mock::given(path("/v2/version"))
        .and(header("authorization", "Bearer kc-2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"version": "3.4.8"})))
        .mount(&ledger)
        .await;

    let idp = HttpTransport::new(keycloak.uri(), Timeouts::DEFAULT).unwrap();
    let tokens = TokenCache::new(ClientCredentials::new(
        idp,
        TOKEN_PATH,
        "liquid-gate",
        "s3cret",
    ));
    let transport = HttpTransport::new(ledger.uri(), Timeouts::DEFAULT).unwrap();
    let client = Client::new(transport, tokens, JitterSleeper);
    let version = Request::get("/v2/version");

    for _ in 0..2 {
        client
            .send(&version, Call::read(), &RetryPolicy::ONCE)
            .await
            .unwrap();
    }
    assert_eq!(received(&keycloak).await, 1, "one token for two calls");

    client
        .send(&version, Call::read(), &RetryPolicy::ONCE)
        .await
        .unwrap();
    assert_eq!(received(&keycloak).await, 2, "a fresh token after the 401");
    assert_eq!(received(&ledger).await, 4);
}
