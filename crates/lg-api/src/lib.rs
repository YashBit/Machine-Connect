//! lg-api: HTTP only (P4). Routes, request parsing, and turning the engine's answers
//! into status codes and JSON. It decides nothing: every question goes to an
//! [`AgentApi`] or an [`OrganisationApi`] (`lg-engine`).
//!
//! Their one home is `spec/api.openapi.json`; tests `api_11` send every worked case in it
//! through these routes. [`app`] is everything the API serves (milestone 8): [`router`]
//! (the agent's, milestone 5) merged with [`organisation_router`] (milestones 6 and 7).
//! [`health_router`] is `/healthz` alone.
//!
//! The agent's endpoints:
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
//!
//! The organisation's endpoints (milestones 6 and 7), each with `Authorization: Bearer <API key>`:
//!
//! | Route | Does |
//! |---|---|
//! | `POST /v1/rail-accounts` | Opens the organisation's account: 201 with the signing request |
//! | `GET /v1/rail-accounts/{id}` | The account, and the request waiting for a signature |
//! | `GET /v1/signing-requests/{id}` | A request, with everything it asks to sign |
//! | `POST /v1/signing-requests/{id}` | The organisation's signature: 202 once sent |
//! | `POST /v1/rail-accounts/{id}/accept-deposits` | Asks to let deposits arrive on their own: 201 with the signing request |
//! | `POST /v1/agents` | Registers an agent: 201 with the signing request |
//! | `GET /v1/agents`, `GET /v1/agents/{id}` | The agents, or one |
//! | `POST /v1/agents/{id}/revoke` | Stops an agent at once, with the request that takes it off the ledger |
//! | `GET /v1/agents/{id}/budgets` | An agent's budgets and what is left of the rolling day |
//! | `GET /v1/receivers` | The approved receivers |
//!
//! 401 no or a wrong key; 403 a member asked for an owner's action; 404 not in this
//! organisation; 409 the state forbids it; 400 malformed; 503 retry; 500 a bug.

use std::sync::Arc;

use axum::Router;
use axum::routing::{get, post};
use lg_engine::agent_api::AgentApi;
use lg_engine::organisation_api::OrganisationApi;

mod dto;
mod org_dto;
mod organisation;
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

/// The organisation's HTTP API (milestones 6 and 7), answering through `engine`.
pub fn organisation_router<E: OrganisationApi>(engine: E) -> Router {
    Router::new()
        .route("/v1/rail-accounts", post(organisation::open_account::<E>))
        .route(
            "/v1/rail-accounts/{rail_account_id}",
            get(organisation::rail_account::<E>),
        )
        .route(
            "/v1/rail-accounts/{rail_account_id}/accept-deposits",
            post(organisation::accept_deposits::<E>),
        )
        .route(
            "/v1/agents",
            post(organisation::register_agent::<E>).get(organisation::agents::<E>),
        )
        .route("/v1/agents/{agent_id}", get(organisation::agent::<E>))
        .route(
            "/v1/agents/{agent_id}/revoke",
            post(organisation::revoke_agent::<E>),
        )
        .route(
            "/v1/agents/{agent_id}/budgets",
            get(organisation::budgets::<E>),
        )
        .route("/v1/receivers", get(organisation::receivers::<E>))
        .route(
            "/v1/signing-requests/{signing_request_id}",
            get(organisation::signing_request::<E>).post(organisation::sign::<E>),
        )
        .with_state(Arc::new(engine))
}

/// `GET /healthz` alone, for an app that serves no agent routes.
pub fn health_router() -> Router {
    Router::new().route("/healthz", get(routes::health))
}

/// Everything the API serves (milestone 8): the agent's routes, `/healthz` among them,
/// and the organisation's.
pub fn app<O: OrganisationApi, A: AgentApi>(organisation: O, agent: A) -> Router {
    router(agent).merge(organisation_router(organisation))
}
