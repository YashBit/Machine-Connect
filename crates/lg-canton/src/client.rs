//! The participant client: one call to the JSON Ledger API, with auth and retries
//! (BUILD_README §3.1, rules 1 and 3).
//!
//! Ported from wallet-backend's `common/services/ledger/ledger_api_base_client.py`
//! (`CantonLedgerApiBaseClient.request`):
//!
//! - Every attempt fetches the current token, so a rotated token is picked up.
//! - Headers the caller sets override the auth header.
//! - Failures retry with backoff; a 404 is never retried.
//! - wallet-backend's `retry=False / True / n` becomes a [`RetryPolicy`]
//!   ([`RetryPolicy::ONCE`], [`RetryPolicy::DEFAULT`], [`RetryPolicy::new`]);
//!   `retry_on_conflict` becomes [`Call::retrying_conflicts`].
//!
//! What changed:
//!
//! - Whether to retry is `lg-rail`'s retry policy's decision, and it knows what the call
//!   does. wallet-backend retries a 500 on any call that asks for retries, including a
//!   write the participant doesn't deduplicate; here such a write never repeats after an
//!   unknown outcome.
//! - A 401 fetches a fresh token and tries once more (wallet-backend: fails). A 401 is
//!   refused before any work, so this is safe for every call, and it doesn't use up an
//!   attempt.
//! - A success whose JSON can't be read is an unknown outcome, not a success.
//! - The HTTP library sits behind [`Transport`], tokens behind [`TokenSource`] and the
//!   backoff wait behind [`Sleeper`]. Production plugs in `reqwest`, the Keycloak cache
//!   and a jittered sleep; tests plug in scripts.
//!
//! Not ported yet: the short-circuit callback (no caller in the wallet-backend files we
//! have uses it; party allocation in milestone 5 may), and the metrics and logging
//! (they come with tracing).

use std::future::Future;
use std::time::Duration;

use lg_rail::{Call, LedgerError, RetryPolicy, UnknownKind, with_retries};
use serde_json::Value;

use crate::error::{TransportFailure, from_http, from_transport};

/// The HTTP methods the Ledger API uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// GET.
    Get,
    /// POST.
    Post,
    /// PUT.
    Put,
    /// PATCH.
    Patch,
    /// DELETE.
    Delete,
}

impl Method {
    /// The method's name on the wire.
    pub const fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
        }
    }
}

/// One call to the participant, before the auth header is added.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    /// The HTTP method.
    pub method: Method,
    /// The path below the participant's base URL, such as `/v2/state/ledger-end`.
    pub path: String,
    /// Query parameters, in order.
    pub query: Vec<(String, String)>,
    /// Extra headers. One named `Authorization` replaces the token's.
    pub headers: Vec<(String, String)>,
    /// The JSON body, if any.
    pub json: Option<Value>,
    /// A timeout for this call only, if it needs one other than the transport's default.
    pub timeout: Option<Duration>,
}

impl Request {
    /// A request with no query, headers, body or timeout of its own.
    pub fn new(method: Method, path: impl Into<String>) -> Self {
        Request {
            method,
            path: path.into(),
            query: Vec::new(),
            headers: Vec::new(),
            json: None,
            timeout: None,
        }
    }

    /// A GET request.
    pub fn get(path: impl Into<String>) -> Self {
        Request::new(Method::Get, path)
    }

    /// A POST request with a JSON body.
    pub fn post(path: impl Into<String>, json: Value) -> Self {
        let mut request = Request::new(Method::Post, path);
        request.json = Some(json);
        request
    }

    /// Adds a query parameter.
    pub fn with_query(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.query.push((name.into(), value.into()));
        self
    }

    /// Adds a header.
    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// Sets a timeout for this call only.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }
}

/// What the participant answered: any status, success or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    /// The HTTP status code.
    pub status: u16,
    /// The body, as received.
    pub body: Vec<u8>,
}

impl Response {
    /// Whether the status is 2xx.
    pub fn is_success(&self) -> bool {
        (200..=299).contains(&self.status)
    }

    /// The body as text; invalid UTF-8 is replaced, never an error.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// The body as JSON. A body that isn't JSON is an unknown outcome: the call may well
    /// have done its work, but we can't read what it says.
    pub fn json(&self) -> Result<Value, LedgerError> {
        serde_json::from_slice(&self.body).map_err(|e| {
            LedgerError::unknown(
                UnknownKind::Other,
                format!("HTTP {}: unreadable JSON answer: {e}", self.status),
            )
        })
    }
}

/// Why the transport got no HTTP answer at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportError {
    /// What kind of failure.
    pub failure: TransportFailure,
    /// What the HTTP library said, for logs.
    pub detail: String,
}

/// Sends one HTTP request to the participant.
pub trait Transport: Send + Sync {
    /// Sends `request` with exactly `headers` (the auth header included). An answer of
    /// any status is `Ok`; only getting no answer at all is `Err`.
    fn send(
        &self,
        request: &Request,
        headers: &[(String, String)],
    ) -> impl Future<Output = Result<Response, TransportError>> + Send;
}

/// Where access tokens come from (the Keycloak cache in production).
pub trait TokenSource: Send + Sync {
    /// A valid access token. A failure here sent nothing to the ledger, so it should be
    /// a definite rejection.
    fn token(&self) -> impl Future<Output = Result<String, LedgerError>> + Send;

    /// Forgets the cached token, so the next [`TokenSource::token`] fetches a fresh one.
    fn invalidate(&self) -> impl Future<Output = ()> + Send;
}

/// Waits between attempts.
pub trait Sleeper: Send + Sync {
    /// Waits before the next attempt. Production waits a random time between zero and
    /// `ceiling` ("full jitter", as wallet-backend's `loop_backoff` does); tests record
    /// the ceiling and return at once.
    fn sleep(&self, ceiling: Duration) -> impl Future<Output = ()> + Send;
}

/// The participant client. See the module docs.
#[derive(Debug)]
pub struct Client<T, A, S> {
    transport: T,
    tokens: A,
    sleeper: S,
}

impl<T: Transport, A: TokenSource, S: Sleeper> Client<T, A, S> {
    /// A client over `transport`, authenticating with `tokens` and waiting with `sleeper`.
    pub fn new(transport: T, tokens: A, sleeper: S) -> Self {
        Client {
            transport,
            tokens,
            sleeper,
        }
    }

    /// Sends `request` as `call` under `policy`. `Ok` is a 2xx answer; every failure is
    /// already a [`LedgerError`], and retries have already happened where safe.
    pub async fn send(
        &self,
        request: &Request,
        call: Call,
        policy: &RetryPolicy,
    ) -> Result<Response, LedgerError> {
        let sleeper = &self.sleeper;
        with_retries(
            policy,
            call,
            move |_attempt| self.attempt(request),
            move |ceiling| sleeper.sleep(ceiling),
        )
        .await
    }

    /// Like [`Client::send`], returning the answer's JSON.
    pub async fn json(
        &self,
        request: &Request,
        call: Call,
        policy: &RetryPolicy,
    ) -> Result<Value, LedgerError> {
        self.send(request, call, policy).await?.json()
    }

    /// One attempt: a current token, and one more try with a fresh token after a 401.
    async fn attempt(&self, request: &Request) -> Result<Response, LedgerError> {
        let token = self.tokens.token().await?;
        let mut response = self.send_once(request, &token).await?;
        if response.status == 401 {
            // Refused before any work was done, so trying again is safe for every call.
            self.tokens.invalidate().await;
            let fresh = self.tokens.token().await?;
            response = self.send_once(request, &fresh).await?;
        }
        if response.is_success() {
            Ok(response)
        } else {
            Err(from_http(response.status, &response.text()))
        }
    }

    async fn send_once(&self, request: &Request, token: &str) -> Result<Response, LedgerError> {
        let headers = headers_with_auth(request, token);
        self.transport
            .send(request, &headers)
            .await
            .map_err(|e| from_transport(e.failure, &e.detail))
    }
}

/// The auth header first, then the request's own headers; an `Authorization` header in
/// the request replaces the token's (wallet-backend: custom headers override auth).
fn headers_with_auth(request: &Request, token: &str) -> Vec<(String, String)> {
    let replaces_auth = request
        .headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("authorization"));
    let mut headers = Vec::with_capacity(request.headers.len() + 1);
    if !replaces_auth {
        headers.push(("Authorization".to_owned(), format!("Bearer {token}")));
    }
    headers.extend(request.headers.iter().cloned());
    headers
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use lg_rail::RejectionKind;
    use serde_json::json;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    type Answer = Result<Response, TransportError>;
    type Sent = (Request, Vec<(String, String)>);

    /// A scripted participant: answers in order, then 200 `{"ok": true}`.
    #[derive(Clone, Default)]
    struct Ledger(Arc<Mutex<(VecDeque<Answer>, Vec<Sent>)>>);

    impl Ledger {
        fn sent(&self) -> Vec<Sent> {
            self.0.lock().unwrap().1.clone()
        }

        fn calls(&self) -> usize {
            self.0.lock().unwrap().1.len()
        }
    }

    impl Transport for Ledger {
        async fn send(&self, request: &Request, headers: &[(String, String)]) -> Answer {
            let mut state = self.0.lock().unwrap();
            state.1.push((request.clone(), headers.to_vec()));
            state
                .0
                .pop_front()
                .unwrap_or_else(|| Ok(ok_json(json!({"ok": true}))))
        }
    }

    /// A token cache: `tok-1`, `tok-2`, … each time it is invalidated.
    #[derive(Clone, Default)]
    struct Tokens(Arc<Mutex<TokenState>>);

    #[derive(Default)]
    struct TokenState {
        current: Option<String>,
        issued: u32,
        asked: u32,
        invalidated: u32,
        fail: bool,
    }

    impl TokenSource for Tokens {
        async fn token(&self) -> Result<String, LedgerError> {
            let mut s = self.0.lock().unwrap();
            s.asked += 1;
            if s.fail {
                return Err(LedgerError::rejected(
                    RejectionKind::Unauthorized,
                    "no token",
                ));
            }
            if s.current.is_none() {
                s.issued += 1;
                s.current = Some(format!("tok-{}", s.issued));
            }
            Ok(s.current.clone().unwrap_or_default())
        }

        async fn invalidate(&self) {
            let mut s = self.0.lock().unwrap();
            s.current = None;
            s.invalidated += 1;
        }
    }

    /// Records each backoff ceiling and returns at once.
    #[derive(Clone, Default)]
    struct Waits(Arc<Mutex<Vec<Duration>>>);

    impl Sleeper for Waits {
        async fn sleep(&self, ceiling: Duration) {
            self.0.lock().unwrap().push(ceiling);
        }
    }

    fn client(answers: Vec<Answer>) -> (Client<Ledger, Tokens, Waits>, Ledger, Tokens, Waits) {
        let ledger = Ledger::default();
        ledger.0.lock().unwrap().0.extend(answers);
        let tokens = Tokens::default();
        let waits = Waits::default();
        let client = Client::new(ledger.clone(), tokens.clone(), waits.clone());
        (client, ledger, tokens, waits)
    }

    fn ok_json(body: Value) -> Response {
        Response {
            status: 200,
            body: body.to_string().into_bytes(),
        }
    }

    fn status(code: u16, body: &str) -> Answer {
        Ok(Response {
            status: code,
            body: body.as_bytes().to_vec(),
        })
    }

    fn canton(code: u16, canton_code: &str, cause: &str) -> Answer {
        let body = json!({"code": canton_code, "cause": cause, "context": {}, "errorCategory": 0});
        status(code, &body.to_string())
    }

    fn lost(failure: TransportFailure) -> Answer {
        Err(TransportError {
            failure,
            detail: "no answer".to_owned(),
        })
    }

    fn policy(attempts: u32) -> RetryPolicy {
        RetryPolicy::new(
            attempts,
            Duration::from_millis(500),
            Duration::from_secs(10),
        )
        .unwrap()
    }

    fn rejected_as(error: &LedgerError) -> Option<RejectionKind> {
        if let LedgerError::DefinitelyRejected { kind, .. } = error {
            Some(*kind)
        } else {
            None
        }
    }

    fn unknown_as(error: &LedgerError) -> Option<UnknownKind> {
        if let LedgerError::OutcomeUnknown { kind, .. } = error {
            Some(*kind)
        } else {
            None
        }
    }

    /// The values of every `Authorization` header sent.
    fn auth(headers: &[(String, String)]) -> Vec<String> {
        headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("authorization"))
            .map(|(_, value)| value.clone())
            .collect()
    }

    fn get() -> Request {
        Request::get("/v2/version")
    }

    #[tokio::test]
    async fn cli_01_a_success_returns_the_body_as_json_text_or_bytes() {
        // wallet-backend: test_simple_get_returns_json, test_result_type_text,
        // test_result_type_raw_returns_bytes.
        let (c, ..) = client(vec![Ok(ok_json(json!({"ok": true})))]);
        let body = c.json(&get(), Call::read(), &RetryPolicy::ONCE).await;
        assert_eq!(body.unwrap(), json!({"ok": true}));

        let (c, ..) = client(vec![status(200, "plain text")]);
        let response = c.send(&get(), Call::read(), &RetryPolicy::ONCE).await;
        assert_eq!(response.unwrap().text(), "plain text");

        let (c, ..) = client(vec![Ok(Response {
            status: 200,
            body: vec![0, 1, 2],
        })]);
        let response = c.send(&get(), Call::read(), &RetryPolicy::ONCE).await;
        assert_eq!(response.unwrap().body, vec![0, 1, 2]);
    }

    #[tokio::test]
    async fn cli_02_every_attempt_carries_the_current_token() {
        // wallet-backend: test_token_is_passed_through_to_every_request.
        let (c, ledger, ..) = client(vec![]);
        c.send(&get(), Call::read(), &RetryPolicy::ONCE)
            .await
            .unwrap();
        assert_eq!(auth(&ledger.sent()[0].1), ["Bearer tok-1"]);

        // wallet-backend: test_auth_headers_refreshed_each_attempt.
        let (c, ledger, tokens, _) = client(vec![status(500, "boom")]);
        c.send(&get(), Call::read(), &RetryPolicy::DEFAULT)
            .await
            .unwrap();
        assert_eq!(ledger.calls(), 2);
        assert_eq!(tokens.0.lock().unwrap().asked, 2, "one token per attempt");

        // wallet-backend: test_custom_headers_override_auth.
        let (c, ledger, ..) = client(vec![]);
        let custom = get().with_header("Authorization", "Bearer custom");
        c.send(&custom, Call::read(), &RetryPolicy::ONCE)
            .await
            .unwrap();
        assert_eq!(auth(&ledger.sent()[0].1), ["Bearer custom"]);
    }

    #[tokio::test]
    async fn cli_03_safe_calls_retry_server_errors_and_timeouts_per_the_policy() {
        // wallet-backend: test_retries_on_500_then_succeeds.
        let (c, ledger, _, waits) = client(vec![status(500, "boom")]);
        assert!(
            c.send(&get(), Call::read(), &RetryPolicy::DEFAULT)
                .await
                .is_ok()
        );
        assert_eq!(ledger.calls(), 2);
        assert_eq!(*waits.0.lock().unwrap(), [Duration::from_secs(1)]);

        // wallet-backend: test_retries_exhausted_raises.
        let (c, ledger, _, waits) =
            client(vec![status(500, "a"), status(502, "b"), status(503, "c")]);
        let error = c
            .send(&get(), Call::read(), &RetryPolicy::DEFAULT)
            .await
            .unwrap_err();
        assert_eq!(unknown_as(&error), Some(UnknownKind::ServerError));
        assert_eq!(ledger.calls(), 3);
        assert_eq!(
            *waits.0.lock().unwrap(),
            [Duration::from_secs(1), Duration::from_secs(2)]
        );

        // wallet-backend: test_retry_false_means_single_attempt.
        let (c, ledger, ..) = client(vec![status(500, "boom")]);
        assert!(
            c.send(&get(), Call::read(), &RetryPolicy::ONCE)
                .await
                .is_err()
        );
        assert_eq!(ledger.calls(), 1);

        // wallet-backend: test_retry_int_overrides_attempt_count.
        let (c, ledger, ..) = client(vec![
            status(500, "a"),
            status(500, "b"),
            status(500, "c"),
            status(500, "d"),
        ]);
        assert!(c.send(&get(), Call::read(), &policy(5)).await.is_ok());
        assert_eq!(ledger.calls(), 5);

        // wallet-backend: test_read_timeout_is_retried, test_connect_timeout_is_retried.
        for failure in [TransportFailure::Timeout, TransportFailure::ConnectionLost] {
            let (c, ledger, ..) = client(vec![lost(failure)]);
            assert!(
                c.send(&get(), Call::read(), &RetryPolicy::DEFAULT)
                    .await
                    .is_ok()
            );
            assert_eq!(ledger.calls(), 2, "{failure:?}");
        }

        // wallet-backend: test_read_timeout_exhausts_retries.
        let timeout = TransportFailure::Timeout;
        let (c, ledger, ..) = client(vec![lost(timeout), lost(timeout), lost(timeout)]);
        let error = c
            .send(&get(), Call::read(), &RetryPolicy::DEFAULT)
            .await
            .unwrap_err();
        assert_eq!(unknown_as(&error), Some(UnknownKind::Timeout));
        assert_eq!(ledger.calls(), 3);

        // wallet-backend: test_mixed_errors_across_retries.
        let (c, ledger, ..) = client(vec![status(503, "unavailable"), lost(timeout)]);
        assert!(
            c.send(&get(), Call::read(), &RetryPolicy::DEFAULT)
                .await
                .is_ok()
        );
        assert_eq!(ledger.calls(), 3);
    }

    #[tokio::test]
    async fn cli_04_definite_and_unsafe_answers_are_not_retried() {
        // wallet-backend: test_400_not_retried, test_403_not_retried,
        // test_404_raises_not_found_error.
        for (code, kind) in [
            (400, RejectionKind::InvalidRequest),
            (403, RejectionKind::Unauthorized),
            (404, RejectionKind::NotFound),
        ] {
            let (c, ledger, ..) = client(vec![status(code, "error")]);
            let error = c
                .send(&get(), Call::read(), &RetryPolicy::DEFAULT)
                .await
                .unwrap_err();
            assert_eq!(rejected_as(&error), Some(kind), "{code}");
            assert_eq!(ledger.calls(), 1, "{code}");
        }

        // wallet-backend: test_409_not_retried_by_default, test_409_retried_when_retry_on_conflict_enabled.
        let (c, ledger, ..) = client(vec![status(409, "conflict")]);
        assert!(
            c.send(&get(), Call::read(), &RetryPolicy::DEFAULT)
                .await
                .is_err()
        );
        assert_eq!(ledger.calls(), 1);
        let (c, ledger, ..) = client(vec![status(409, "conflict")]);
        let conflicts = Call::read().retrying_conflicts();
        assert!(
            c.send(&get(), conflicts, &RetryPolicy::DEFAULT)
                .await
                .is_ok()
        );
        assert_eq!(ledger.calls(), 2);

        // wallet-backend: test_grpc_unavailable_not_retried.
        let (c, ledger, ..) = client(vec![canton(503, "UNAVAILABLE", "Service shutting down")]);
        assert!(
            c.send(&get(), Call::read(), &RetryPolicy::DEFAULT)
                .await
                .is_err()
        );
        assert_eq!(ledger.calls(), 1);

        // wallet-backend: test_grpc_failed_precondition_new_retryable_causes_are_retried.
        let busy = canton(
            400,
            "FAILED_PRECONDITION",
            "SEQUENCER_BACKPRESSURE(domain123)",
        );
        let (c, ledger, ..) = client(vec![busy]);
        let write = Call::deduplicated_write();
        assert!(c.send(&get(), write, &RetryPolicy::DEFAULT).await.is_ok());
        assert_eq!(ledger.calls(), 2);

        // wallet-backend: test_grpc_failed_precondition_unknown_cause_not_retried.
        let other = canton(400, "FAILED_PRECONDITION", "SOME_OTHER_CAUSE");
        let (c, ledger, ..) = client(vec![other]);
        assert!(c.send(&get(), write, &RetryPolicy::DEFAULT).await.is_err());
        assert_eq!(ledger.calls(), 1);
    }

    #[tokio::test]
    async fn cli_05_a_write_without_deduplication_never_repeats_an_unknown_outcome() {
        let write = Call::undeduplicated_write();
        for answer in [lost(TransportFailure::Timeout), status(500, "boom")] {
            let (c, ledger, ..) = client(vec![answer]);
            let error = c
                .send(&get(), write, &RetryPolicy::DEFAULT)
                .await
                .unwrap_err();
            assert!(!error.nothing_happened());
            assert_eq!(ledger.calls(), 1, "it may have executed: never sent again");
        }
        // The participant deduplicates this one, so it may repeat.
        let (c, ledger, ..) = client(vec![lost(TransportFailure::Timeout)]);
        let dedup = Call::deduplicated_write();
        assert!(c.send(&get(), dedup, &RetryPolicy::DEFAULT).await.is_ok());
        assert_eq!(ledger.calls(), 2);
    }

    #[tokio::test]
    async fn cli_06_a_refused_token_is_refreshed_once() {
        // One fresh token after a 401, even with a single attempt.
        let (c, ledger, tokens, _) = client(vec![status(401, "expired")]);
        assert!(
            c.send(&get(), Call::read(), &RetryPolicy::ONCE)
                .await
                .is_ok()
        );
        let sent = ledger.sent();
        assert_eq!(auth(&sent[0].1), ["Bearer tok-1"]);
        assert_eq!(auth(&sent[1].1), ["Bearer tok-2"]);
        assert_eq!(tokens.0.lock().unwrap().invalidated, 1);

        // A second 401 is a definite rejection, not retried.
        let (c, ledger, ..) = client(vec![status(401, "no"), status(401, "still no")]);
        let error = c
            .send(&get(), Call::read(), &RetryPolicy::DEFAULT)
            .await
            .unwrap_err();
        assert_eq!(rejected_as(&error), Some(RejectionKind::Unauthorized));
        assert_eq!(ledger.calls(), 2);

        // Safe even for a write without deduplication: a 401 did no work.
        let (c, ledger, ..) = client(vec![status(401, "expired")]);
        let write = Call::undeduplicated_write();
        assert!(c.send(&get(), write, &RetryPolicy::ONCE).await.is_ok());
        assert_eq!(ledger.calls(), 2);
    }

    #[tokio::test]
    async fn cli_07_the_body_query_and_headers_reach_the_transport() {
        // wallet-backend: test_json_body_forwarded_to_transport,
        // test_query_params_forwarded_to_transport.
        let request = Request::post(
            "/v2/commands/submit-and-wait",
            json!({"amount": 100, "currency": "USD"}),
        )
        .with_query("q", "test")
        .with_query("page", "2")
        .with_header("X-Trace", "abc")
        .with_timeout(Duration::from_secs(120));
        let (c, ledger, ..) = client(vec![]);
        c.send(&request, Call::deduplicated_write(), &RetryPolicy::ONCE)
            .await
            .unwrap();
        let all = ledger.sent();
        let (sent, headers) = &all[0];
        assert_eq!(sent, &request);
        assert_eq!(sent.method.as_str(), "POST");
        assert!(headers.contains(&("X-Trace".to_owned(), "abc".to_owned())));
    }

    #[tokio::test]
    async fn cli_08_without_a_token_nothing_is_sent() {
        let (c, ledger, tokens, _) = client(vec![]);
        tokens.0.lock().unwrap().fail = true;
        let error = c
            .send(&get(), Call::read(), &RetryPolicy::DEFAULT)
            .await
            .unwrap_err();
        assert!(error.nothing_happened());
        assert_eq!(ledger.calls(), 0);
    }

    #[tokio::test]
    async fn cli_09_an_unreadable_success_is_an_unknown_outcome() {
        let (c, ..) = client(vec![status(200, "not json")]);
        let error = c
            .json(&get(), Call::read(), &RetryPolicy::ONCE)
            .await
            .unwrap_err();
        assert_eq!(unknown_as(&error), Some(UnknownKind::Other));
        assert!(!error.nothing_happened());
    }
}
