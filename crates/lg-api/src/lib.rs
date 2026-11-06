//! lg-api: HTTP only (P4). Routes, request parsing, and turning the engine's answers
//! into status codes and JSON. It decides nothing: every question goes to an
//! [`AgentApi`] (`lg-engine`).
//!
//! The agent's endpoints (milestone 5). Their one home is `spec/api.openapi.json`;
//! test `api_11` sends every worked case in it through these routes.
//!
//! | Route | Does |
//! |---|---|
//! | `GET /healthz` | 200 while the process is up |
//! | `GET /v1/fees?rail=canton` | The fee legs a payment must sign now |
//! | `POST /v1/payments` | Submits one signed payment; its id is also its idempotency key |
//! | `GET /v1/payments/{payment_id}` | A payment's status; the `lg-` headers carry the agent's signature |
//!
//! Status codes, and what the SDK does with each:
//!
//! - 200: an answer about the payment (`pending`, `settled`, `failed`).
//! - 422: refused, with a `reason` from `spec/reasons.json`.
//! - 404: `not_received`: Liquid Gate has never seen this payment id.
//! - 400: `invalid_request`: the request was malformed. A bug; never retried.
//! - 401: `unauthenticated`: the agent's signature is missing or wrong.
//! - 503: `unavailable`: retry under the same payment id. 500: `internal`: a bug.

use std::sync::Arc;

use axum::Router;
use axum::routing::{get, post};
use lg_engine::agent_api::AgentApi;

mod dto;
mod routes;

/// The agent's HTTP API, answering through `engine`.
pub fn router<E: AgentApi>(engine: E) -> Router {
    Router::new()
        .route("/healthz", get(routes::health))
        .route("/v1/fees", get(routes::fees::<E>))
        .route("/v1/payments", post(routes::submit::<E>))
        .route("/v1/payments/{payment_id}", get(routes::status::<E>))
        .with_state(Arc::new(engine))
}
