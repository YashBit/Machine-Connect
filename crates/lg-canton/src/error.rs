//! Canton's failures, mapped onto [`LedgerError`] (BUILD_README §3.1, rules 1 and 3).
//!
//! Every failed call to the participant becomes exactly one of the two outcomes
//! `lg-rail` knows: *definitely rejected* (nothing happened) or *outcome unknown* (it
//! may have happened). The kind inside tells the caller what to do next. Whether a
//! retry is safe is decided by `lg-rail`'s retry policy, not here.
//!
//! Ported from wallet-backend's `common/services/ledger/error.py`
//! (`LedgerError.from_exception`) and the drain's `definitive_rejection` (400, 403,
//! 404, 409 and 422 are definite). The checks run in this order:
//!
//! 1. Canton says `UNAVAILABLE`: unknown, never retried. Canton says
//!    `DEADLINE_EXCEEDED`: unknown, a timeout.
//! 2. Any 5xx: unknown, a server error.
//! 3. Anything else that isn't a 4xx: unknown.
//! 4. "Already submitted" anywhere in the body: unknown, a duplicate.
//! 5. Canton says `FAILED_PRECONDITION` or `NOT_FOUND` and the cause starts with a known
//!    cause: busy, or a stale contract.
//! 6. 409: a conflict.
//! 7. A known cause anywhere in the body, so a 404 naming `CONTRACT_NOT_FOUND` is a
//!    stale contract, not a missing endpoint.
//! 8. 404 not found; 401 and 403 unauthorized; 400 and 422 a ledger rule when Canton
//!    says `FAILED_PRECONDITION`, else an invalid request. Any other 4xx: unknown.
//!
//! Last, when Canton says `definiteAnswer: false`, the answer is never a rejection.
//!
//! What changed from wallet-backend. Every change leans towards *unknown*, except where
//! nothing can have happened:
//!
//! - Only a 4xx can be a rejection. wallet-backend would also treat a 5xx carrying a
//!   busy cause as busy; Canton sends those as 400, so this only closes an edge.
//! - `DEADLINE_EXCEEDED`, "already submitted" (`DUPLICATE_COMMAND`,
//!   `SUBMISSION_ALREADY_IN_FLIGHT`) and `definiteAnswer: false` are unknown, whatever
//!   the status: the first submission may have executed (decision D20).
//! - 401 is a rejection (wallet-backend: unknown). Authentication fails before any work.
//! - A 400 or 422 that Canton classes as `FAILED_PRECONDITION` is a ledger rule (a Daml
//!   assertion such as "Nonce mismatch"), not an invalid request.
//! - "No synchronizer" causes are busy. wallet-backend lists them as retryable but never
//!   detects them. Both spellings (`DOMAIN`, `SYNCHRONIZER`) are matched.
//! - `errorCategory` is not used. The spec we pin gives only its type, not what each
//!   number means, and acting on a guess could release money.

use lg_rail::{LedgerError, RejectionKind, UnknownKind};
use serde_json::Value;

/// Causes meaning the ledger was too busy and committed nothing.
const BUSY_CAUSES: [&str; 8] = [
    "MEDIATOR_SAYS_TX_TIMED_OUT",
    "SEQUENCER_OVERLOADED",
    "SEQUENCER_BACKPRESSURE",
    "NOT_SEQUENCED_TIMEOUT",
    "NO_SYNCHRONIZER_FOR_SUBMISSION",
    "NO_DOMAIN_FOR_SUBMISSION",
    "PARTY_ALLOCATION_WITHOUT_CONNECTED_SYNCHRONIZER",
    "PARTY_ALLOCATION_WITHOUT_CONNECTED_DOMAIN",
];

/// Causes meaning a contract the command named is no longer active.
const STALE_CAUSES: [&str; 1] = ["CONTRACT_NOT_FOUND"];

/// Causes meaning this exact command was already submitted.
const DUPLICATE_CAUSES: [&str; 2] = ["DUPLICATE_COMMAND", "SUBMISSION_ALREADY_IN_FLIGHT"];

/// gRPC status names, indexed by their code (the gRPC spec's `enum Code`).
const GRPC_NAMES: [&str; 17] = [
    "OK",
    "CANCELLED",
    "UNKNOWN",
    "INVALID_ARGUMENT",
    "DEADLINE_EXCEEDED",
    "NOT_FOUND",
    "ALREADY_EXISTS",
    "PERMISSION_DENIED",
    "RESOURCE_EXHAUSTED",
    "FAILED_PRECONDITION",
    "ABORTED",
    "OUT_OF_RANGE",
    "UNIMPLEMENTED",
    "INTERNAL",
    "UNAVAILABLE",
    "DATA_LOSS",
    "UNAUTHENTICATED",
];

/// Canton's error body (`JsCantonError` in the participant's OpenAPI spec): the fields
/// this module acts on. Everything else stays in the detail text only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CantonError {
    /// Canton's error code: an error id such as `CONTRACT_NOT_FOUND`, or a gRPC status
    /// name such as `FAILED_PRECONDITION` when the JSON API could decode no more.
    pub code: String,
    /// The human-readable cause. It often starts with the error id.
    pub cause: String,
    /// The gRPC status code, when Canton includes it.
    pub grpc_code_value: Option<i64>,
    /// Canton's own view of whether the outcome is known, when it includes one.
    pub definite_answer: Option<bool>,
}

impl CantonError {
    /// Reads a `JsCantonError` body. `None` unless the body is a JSON object with a
    /// string `code` and a string `cause`.
    pub fn parse(body: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(body).ok()?;
        let object = value.as_object()?;
        Some(CantonError {
            code: object.get("code")?.as_str()?.to_owned(),
            cause: object.get("cause")?.as_str()?.to_owned(),
            grpc_code_value: object.get("grpcCodeValue").and_then(Value::as_i64),
            definite_answer: object.get("definiteAnswer").and_then(Value::as_bool),
        })
    }

    /// The gRPC status: from `grpcCodeValue`, else from a `code` that is a status name.
    pub fn grpc_status(&self) -> Option<&'static str> {
        let by_value = self
            .grpc_code_value
            .and_then(|value| usize::try_from(value).ok())
            .and_then(|index| GRPC_NAMES.get(index).copied());
        by_value.or_else(|| GRPC_NAMES.into_iter().find(|name| *name == self.code))
    }
}

/// How a request failed before any HTTP answer arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportFailure {
    /// No answer in time, while connecting or reading (wallet-backend: `ReadTimeout`,
    /// `ConnectTimeout`).
    Timeout,
    /// The connection failed, or dropped before a full answer arrived.
    ConnectionLost,
    /// The request couldn't be built (a bad header, an unusable URL), so it never left.
    NotSent,
}

/// A transport failure as a [`LedgerError`]: *outcome unknown*, since the request may
/// have reached the participant, unless it was never sent.
pub fn from_transport(failure: TransportFailure, detail: &str) -> LedgerError {
    match failure {
        TransportFailure::Timeout => LedgerError::unknown(UnknownKind::Timeout, detail),
        TransportFailure::ConnectionLost => {
            LedgerError::unknown(UnknownKind::ConnectionLost, detail)
        }
        TransportFailure::NotSent => LedgerError::rejected(RejectionKind::InvalidRequest, detail),
    }
}

/// A non-success HTTP answer from the participant as a [`LedgerError`]. `status` is the
/// HTTP status code; `body` is the response body as text, which may be empty or not
/// JSON at all. See the module docs for the order of the checks.
pub fn from_http(status: u16, body: &str) -> LedgerError {
    let canton = CantonError::parse(body);
    let detail = describe(status, canton.as_ref(), body);
    let error = classify(status, canton.as_ref(), body, &detail);
    let not_definite = canton.as_ref().and_then(|c| c.definite_answer) == Some(false);
    if error.nothing_happened() && not_definite {
        return LedgerError::unknown(
            UnknownKind::Other,
            format!("{detail} (Canton: not a definite answer)"),
        );
    }
    error
}

/// A command's completion with a non-zero status as a [`LedgerError`]. The completion is
/// the ledger's final word that this submission didn't commit, so it is a definite
/// rejection; except a duplicate, which says that another submission of the same command
/// may have.
pub(crate) fn from_completion(code: i64, message: &str) -> LedgerError {
    let grpc = usize::try_from(code)
        .ok()
        .and_then(|index| GRPC_NAMES.get(index).copied())
        .unwrap_or("UNKNOWN");
    let detail = format!("completion {grpc}: {message}");
    if grpc == "ALREADY_EXISTS"
        || DUPLICATE_CAUSES
            .into_iter()
            .any(|cause| message.contains(cause))
    {
        return LedgerError::unknown(UnknownKind::Duplicate, detail);
    }
    let kind = known_cause(|cause| message.contains(cause)).unwrap_or(match grpc {
        "ABORTED" | "UNAVAILABLE" | "DEADLINE_EXCEEDED" | "RESOURCE_EXHAUSTED" => {
            RejectionKind::Busy
        }
        "PERMISSION_DENIED" | "UNAUTHENTICATED" => RejectionKind::Unauthorized,
        "NOT_FOUND" => RejectionKind::NotFound,
        "FAILED_PRECONDITION" => RejectionKind::LedgerRule,
        "INVALID_ARGUMENT" => RejectionKind::InvalidRequest,
        _ => RejectionKind::Other,
    });
    LedgerError::rejected(kind, detail)
}

fn classify(status: u16, canton: Option<&CantonError>, body: &str, detail: &str) -> LedgerError {
    let rejected = |kind: RejectionKind| LedgerError::rejected(kind, detail);
    let unknown = |kind: UnknownKind| LedgerError::unknown(kind, detail);
    let grpc = canton.and_then(CantonError::grpc_status);

    // 1. Canton's own word that it is unavailable or ran out of time.
    match grpc {
        Some("UNAVAILABLE") => return unknown(UnknownKind::Unavailable),
        Some("DEADLINE_EXCEEDED") => return unknown(UnknownKind::Timeout),
        _ => {}
    }
    // 2 and 3. Only a 4xx can say nothing happened.
    if (500..=599).contains(&status) {
        return unknown(UnknownKind::ServerError);
    }
    if !(400..=499).contains(&status) {
        return unknown(UnknownKind::Other);
    }
    // 4. Already submitted: the first submission may have executed.
    if DUPLICATE_CAUSES
        .into_iter()
        .any(|cause| body.contains(cause))
    {
        return unknown(UnknownKind::Duplicate);
    }
    // 5. A known cause at the start of a precondition or not-found error.
    if matches!(grpc, Some("FAILED_PRECONDITION" | "NOT_FOUND"))
        && let Some(c) = canton
        && let Some(kind) = known_cause(|cause| c.cause.starts_with(cause))
    {
        return rejected(kind);
    }
    // 6. A conflict.
    if status == 409 {
        return rejected(RejectionKind::Conflict);
    }
    // 7. A known cause anywhere in the body.
    if let Some(kind) = known_cause(|cause| body.contains(cause)) {
        return rejected(kind);
    }
    // 8. The rest of the drain's definite list.
    match status {
        404 => rejected(RejectionKind::NotFound),
        401 | 403 => rejected(RejectionKind::Unauthorized),
        400 | 422 if grpc == Some("FAILED_PRECONDITION") => rejected(RejectionKind::LedgerRule),
        400 | 422 => rejected(RejectionKind::InvalidRequest),
        _ => unknown(UnknownKind::Other),
    }
}

/// The known cause that `found` reports, if any: busy first, then a stale contract.
fn known_cause(found: impl Fn(&str) -> bool + Copy) -> Option<RejectionKind> {
    if BUSY_CAUSES.into_iter().any(found) {
        Some(RejectionKind::Busy)
    } else if STALE_CAUSES.into_iter().any(found) {
        Some(RejectionKind::StaleContract)
    } else {
        None
    }
}

/// A short description for logs: the status, then Canton's code and cause, else the
/// body's message, else its text (wallet-backend's `extract_ledger_http_error_detail`).
/// `lg-rail` bounds its length.
fn describe(status: u16, canton: Option<&CantonError>, body: &str) -> String {
    if let Some(c) = canton {
        let cause = c.cause.trim();
        return if cause.is_empty() {
            format!("HTTP {status} {}", c.code)
        } else {
            format!("HTTP {status} {}: {cause}", c.code)
        };
    }
    let from_json = serde_json::from_str::<Value>(body).ok().and_then(|value| {
        ["cause", "message", "detail", "error"]
            .into_iter()
            .find_map(|key| {
                let text = value.get(key)?.as_str()?.trim();
                if text.is_empty() {
                    None
                } else {
                    Some(text.to_owned())
                }
            })
    });
    let text = from_json.unwrap_or_else(|| body.trim().to_owned());
    if text.is_empty() {
        format!("HTTP {status}")
    } else {
        format!("HTTP {status}: {text}")
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::test_support::canton_body;
    use lg_rail::{Call, Decision, RetryPolicy};
    use proptest::prelude::*;
    use serde_json::json;

    fn canton(status: u16, code: &str, cause: &str) -> LedgerError {
        from_http(status, &canton_body(code, cause))
    }

    /// Whether `lg-rail`'s default policy retries `call` after this first failure.
    fn retried(call: Call, error: &LedgerError) -> bool {
        matches!(
            RetryPolicy::DEFAULT.decide(call, 1, error),
            Decision::RetryAfter(_)
        )
    }

    #[test]
    fn cer_01_timeouts_lost_connections_and_server_errors_are_unknown() {
        // wallet-backend: test_canton_error_with_500_plain_body_retried_as_server_error.
        for status in [500, 502, 503, 504] {
            let error = from_http(status, "Internal Server Error");
            assert_eq!(
                error.unknown_kind(),
                Some(UnknownKind::ServerError),
                "{status}"
            );
            assert!(retried(Call::read(), &error), "{status}");
            assert!(!retried(Call::undeduplicated_write(), &error), "{status}");
        }
        // wallet-backend: test_read_timeout_is_retried, test_connect_timeout_is_retried.
        let timeout = from_transport(TransportFailure::Timeout, "read timed out");
        assert_eq!(timeout.unknown_kind(), Some(UnknownKind::Timeout));
        assert!(retried(Call::read(), &timeout));
        let lost = from_transport(TransportFailure::ConnectionLost, "connection reset");
        assert_eq!(lost.unknown_kind(), Some(UnknownKind::ConnectionLost));
    }

    #[test]
    fn cer_01_canton_unavailable_and_deadlines_are_unknown_whatever_the_status() {
        // wallet-backend: test_grpc_unavailable_not_retried.
        let unavailable = canton(503, "UNAVAILABLE", "Service shutting down");
        assert_eq!(unavailable.unknown_kind(), Some(UnknownKind::Unavailable));
        assert!(!retried(Call::read(), &unavailable));
        // Canton's deadline is unknown even on a 4xx.
        let by_value = json!({
            "code": "SOME_TIMEOUT", "cause": "timed out", "context": {}, "errorCategory": 0,
            "grpcCodeValue": 4
        })
        .to_string();
        assert_eq!(
            from_http(400, &by_value).unknown_kind(),
            Some(UnknownKind::Timeout)
        );
        assert_eq!(
            canton(504, "DEADLINE_EXCEEDED", "timed out").unknown_kind(),
            Some(UnknownKind::Timeout)
        );
    }

    #[test]
    fn cer_02_busy_causes_are_rejections_worth_retrying() {
        // wallet-backend: test_grpc_failed_precondition_new_retryable_causes_are_retried.
        for cause in BUSY_CAUSES {
            // A gRPC status name, with the error id at the start of the cause.
            let error = canton(400, "FAILED_PRECONDITION", &format!("{cause}(domain123)"));
            assert_eq!(error.rejection_kind(), Some(RejectionKind::Busy), "{cause}");
            assert!(retried(Call::deduplicated_write(), &error), "{cause}");
            assert!(
                retried(Call::undeduplicated_write(), &error),
                "nothing committed: {cause}"
            );
            // A decoded Canton error: the error id is the code.
            let error = canton(400, cause, "the ledger is busy");
            assert_eq!(error.rejection_kind(), Some(RejectionKind::Busy), "{cause}");
        }
    }

    #[test]
    fn cer_03_a_missing_contract_is_stale_and_a_bare_404_is_not_found() {
        let error = canton(
            404,
            "NOT_FOUND",
            "CONTRACT_NOT_FOUND(11,abc): Contract could not be found",
        );
        assert_eq!(error.rejection_kind(), Some(RejectionKind::StaleContract));
        let error = canton(404, "CONTRACT_NOT_FOUND", "Contract could not be found");
        assert_eq!(error.rejection_kind(), Some(RejectionKind::StaleContract));
        let error = from_http(400, "CONTRACT_NOT_FOUND: 00ab");
        assert_eq!(error.rejection_kind(), Some(RejectionKind::StaleContract));
        // wallet-backend: test_404_raises_not_found_error.
        let missing = from_http(404, "error");
        assert_eq!(missing.rejection_kind(), Some(RejectionKind::NotFound));
        assert!(!retried(Call::read(), &missing));
    }

    #[test]
    fn cer_04_client_errors_are_definite_and_not_retried() {
        // wallet-backend: test_400_not_retried, test_401_not_retried, test_403_not_retried.
        assert_eq!(
            from_http(400, "error").rejection_kind(),
            Some(RejectionKind::InvalidRequest)
        );
        assert_eq!(
            from_http(422, "error").rejection_kind(),
            Some(RejectionKind::InvalidRequest)
        );
        assert_eq!(
            from_http(401, "error").rejection_kind(),
            Some(RejectionKind::Unauthorized)
        );
        assert_eq!(
            from_http(403, "error").rejection_kind(),
            Some(RejectionKind::Unauthorized)
        );
        for status in [400, 401, 403, 404, 422] {
            assert!(
                !retried(Call::read(), &from_http(status, "error")),
                "{status}"
            );
        }
        // wallet-backend: test_409_not_retried_by_default, test_409_retried_when_retry_on_conflict_enabled.
        let conflict = from_http(409, "error");
        assert_eq!(conflict.rejection_kind(), Some(RejectionKind::Conflict));
        assert!(!retried(Call::read(), &conflict));
        assert!(retried(Call::read().retrying_conflicts(), &conflict));
        // wallet-backend: test_grpc_failed_precondition_unknown_cause_not_retried.
        let other = canton(400, "FAILED_PRECONDITION", "SOME_OTHER_CAUSE");
        assert_eq!(other.rejection_kind(), Some(RejectionKind::LedgerRule));
        assert!(!retried(Call::deduplicated_write(), &other));
        // A decoded Daml failure: the gRPC status comes from grpcCodeValue (9).
        let assertion = json!({
            "code": "DAML_INTERPRETATION_ERROR", "cause": "Nonce mismatch", "context": {},
            "errorCategory": 0, "grpcCodeValue": 9
        })
        .to_string();
        assert_eq!(
            from_http(400, &assertion).rejection_kind(),
            Some(RejectionKind::LedgerRule)
        );
        // A request that was never sent is the one transport failure that is definite.
        let unsent = from_transport(TransportFailure::NotSent, "invalid header name");
        assert_eq!(unsent.rejection_kind(), Some(RejectionKind::InvalidRequest));
        // Statuses outside the drain's list stay unknown and are never retried.
        for status in [405, 413, 429] {
            let error = from_http(status, "error");
            assert_eq!(error.unknown_kind(), Some(UnknownKind::Other), "{status}");
            assert!(!retried(Call::read(), &error), "{status}");
        }
    }

    #[test]
    fn cer_05_already_submitted_is_unknown_even_on_409() {
        for cause in DUPLICATE_CAUSES {
            for error in [
                canton(
                    409,
                    "ALREADY_EXISTS",
                    &format!("{cause}(10,abc): already submitted"),
                ),
                canton(409, cause, "already submitted"),
            ] {
                assert_eq!(
                    error.unknown_kind(),
                    Some(UnknownKind::Duplicate),
                    "{cause}"
                );
                assert!(!error.nothing_happened(), "{cause}");
                assert!(!retried(Call::deduplicated_write(), &error), "{cause}");
            }
        }
    }

    #[test]
    fn cer_06_a_not_definite_answer_is_never_a_rejection() {
        let body = |definite: bool| {
            json!({
                "code": "FAILED_PRECONDITION", "cause": "SEQUENCER_BACKPRESSURE(x)",
                "context": {}, "errorCategory": 0, "definiteAnswer": definite
            })
            .to_string()
        };
        let not_definite = from_http(400, &body(false));
        assert!(!not_definite.nothing_happened());
        assert_eq!(not_definite.unknown_kind(), Some(UnknownKind::Other));
        assert_eq!(
            from_http(400, &body(true)).rejection_kind(),
            Some(RejectionKind::Busy)
        );
        // A definite answer never turns a server error into a rejection.
        let server = json!({
            "code": "INTERNAL", "cause": "boom", "context": {}, "errorCategory": 0,
            "definiteAnswer": true
        })
        .to_string();
        assert_eq!(
            from_http(500, &server).unknown_kind(),
            Some(UnknownKind::ServerError)
        );
    }

    fn bodies() -> impl Strategy<Value = String> {
        let code = prop_oneof![
            Just("FAILED_PRECONDITION".to_owned()),
            Just("UNAVAILABLE".to_owned()),
            Just("NOT_FOUND".to_owned()),
            "[A-Z_]{1,40}",
        ];
        let cause = prop_oneof![
            Just("SEQUENCER_BACKPRESSURE(x)".to_owned()),
            Just("DUPLICATE_COMMAND(x)".to_owned()),
            Just("CONTRACT_NOT_FOUND(x)".to_owned()),
            ".{0,80}",
        ];
        let canton_like = (
            code,
            cause,
            proptest::option::of(any::<bool>()),
            proptest::option::of(0i64..20),
        )
            .prop_map(|(code, cause, definite, grpc)| {
                let mut body =
                    json!({"code": code, "cause": cause, "context": {}, "errorCategory": 0});
                if let Some(definite) = definite {
                    body["definiteAnswer"] = definite.into();
                }
                if let Some(grpc) = grpc {
                    body["grpcCodeValue"] = grpc.into();
                }
                body.to_string()
            });
        prop_oneof![any::<String>(), canton_like]
    }

    proptest! {
        #[test]
        fn cer_07_only_a_4xx_can_be_a_rejection_and_nothing_panics(
            status in 100u16..600,
            body in bodies()
        ) {
            let error = from_http(status, &body);
            if !(400..=499).contains(&status) {
                prop_assert!(!error.nothing_happened(), "{} {}", status, body);
            }
            if CantonError::parse(&body).and_then(|c| c.definite_answer) == Some(false) {
                prop_assert!(!error.nothing_happened(), "{} {}", status, body);
            }
        }
    }

    #[test]
    fn cer_08_the_detail_names_status_code_and_cause() {
        let parsed = CantonError::parse(&canton_body("FAILED_PRECONDITION", " SOME_OTHER_CAUSE "));
        assert_eq!(
            describe(400, parsed.as_ref(), ""),
            "HTTP 400 FAILED_PRECONDITION: SOME_OTHER_CAUSE"
        );
        assert_eq!(
            describe(502, None, " Bad Gateway \n"),
            "HTTP 502: Bad Gateway"
        );
        assert_eq!(
            describe(400, None, r#"{"message": "bad json"}"#),
            "HTTP 400: bad json"
        );
        assert_eq!(describe(500, None, ""), "HTTP 500");
        // Canton's body is read only when it has a string code and cause.
        assert_eq!(CantonError::parse("not json"), None);
        assert_eq!(CantonError::parse(r#"{"code": 1, "cause": "x"}"#), None);
        assert_eq!(CantonError::parse(r#"["code", "cause"]"#), None);
        let plain = CantonError::parse(&canton_body("UNAVAILABLE", "down")).unwrap();
        assert_eq!(plain.grpc_status(), Some("UNAVAILABLE"));
        assert_eq!(plain.definite_answer, None);
        let by_value =
            CantonError::parse(r#"{"code": "X", "cause": "y", "grpcCodeValue": 9}"#).unwrap();
        assert_eq!(by_value.grpc_status(), Some("FAILED_PRECONDITION"));
        let out_of_range =
            CantonError::parse(r#"{"code": "X", "cause": "y", "grpcCodeValue": 99}"#).unwrap();
        assert_eq!(out_of_range.grpc_status(), None);
    }
}
