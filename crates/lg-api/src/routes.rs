//! The handlers: HTTP in, one [`AgentApi`] call, HTTP out.

use std::sync::Arc;

use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use lg_core::{PaymentId, PaymentStatus, Reason};
use lg_engine::agent_api::{AgentApi, AgentRequest, EngineError, PaymentAnswer};

use crate::dto::{ErrorBody, FeeBody, FeesBody, FeesQuery, PaymentBody, PaymentRequest};

/// `GET /healthz`
pub(crate) async fn health() -> StatusCode {
    StatusCode::OK
}

/// `GET /v1/fees?rail=…`
pub(crate) async fn fees<E: AgentApi>(
    State(engine): State<Arc<E>>,
    query: Result<Query<FeesQuery>, QueryRejection>,
) -> Response {
    let Query(query) = match query {
        Ok(query) => query,
        Err(rejection) => return invalid(rejection.body_text()),
    };
    match engine.fee_quote(&query.rail).await {
        Ok(legs) => Json(FeesBody {
            rail: query.rail,
            fees: legs.into_iter().map(FeeBody::from).collect(),
        })
        .into_response(),
        Err(error) => engine_failure(error),
    }
}

/// `POST /v1/payments`
pub(crate) async fn submit<E: AgentApi>(
    State(engine): State<Arc<E>>,
    body: Result<Json<PaymentRequest>, JsonRejection>,
) -> Response {
    let Json(request) = match body {
        Ok(body) => body,
        Err(rejection) => return invalid(rejection.body_text()),
    };
    let Ok(payment_id) = PaymentId::parse(&request.payment_id) else {
        return invalid("payment_id must be `pay_` and a lowercase, hyphenated UUID".to_owned());
    };
    match engine
        .submit_payment(request.into_submitted(payment_id.clone()))
        .await
    {
        Ok(answer) => about_payment(&payment_id, answer),
        Err(error) => engine_failure(error),
    }
}

/// `GET /v1/payments/{payment_id}`
pub(crate) async fn status<E: AgentApi>(
    State(engine): State<Arc<E>>,
    Path(payment_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Ok(payment_id) = PaymentId::parse(&payment_id) else {
        return invalid("payment_id must be `pay_` and a lowercase, hyphenated UUID".to_owned());
    };
    let path = format!("/v1/payments/{payment_id}");
    let Some(caller) = agent_request(&headers, "GET", path) else {
        return failure(
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
            "an agent request carries lg-registration-id, lg-timestamp, lg-nonce and lg-signature"
                .to_owned(),
        );
    };
    match engine.payment_status(caller, payment_id.clone()).await {
        Ok(answer) => about_payment(&payment_id, answer),
        Err(error) => engine_failure(error),
    }
}

/// Reads the agent's signed-request headers. Checking the signature is the engine's job.
fn agent_request(headers: &HeaderMap, method: &str, path: String) -> Option<AgentRequest> {
    let text = |name: &str| -> Option<String> {
        let value = headers.get(name)?.to_str().ok()?;
        (!value.is_empty()).then(|| value.to_owned())
    };
    Some(AgentRequest {
        registration_id: text("lg-registration-id")?,
        timestamp: text("lg-timestamp")?.parse().ok()?,
        nonce: text("lg-nonce")?,
        signature: text("lg-signature")?,
        method: method.to_owned(),
        path,
    })
}

fn about_payment(payment_id: &PaymentId, answer: PaymentAnswer) -> Response {
    let status = if answer.reason == Some(Reason::NotReceived) {
        StatusCode::NOT_FOUND
    } else if answer.status == PaymentStatus::Refused {
        StatusCode::UNPROCESSABLE_ENTITY
    } else {
        StatusCode::OK
    };
    (status, Json(PaymentBody::new(payment_id, answer))).into_response()
}

fn engine_failure(error: EngineError) -> Response {
    match error {
        EngineError::Unauthenticated => failure(
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
            "the agent's signature did not verify".to_owned(),
        ),
        EngineError::Unavailable(_) => failure(
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "Liquid Gate can't answer right now; retry with the same payment id".to_owned(),
        ),
        // The detail stays inside: it may name internals. Logging arrives with lg-runtime.
        EngineError::Internal(_) => failure(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "internal error".to_owned(),
        ),
    }
}

pub(crate) fn invalid(detail: String) -> Response {
    failure(StatusCode::BAD_REQUEST, "invalid_request", detail)
}

pub(crate) fn failure(status: StatusCode, error: &'static str, detail: String) -> Response {
    (status, Json(ErrorBody { error, detail })).into_response()
}
