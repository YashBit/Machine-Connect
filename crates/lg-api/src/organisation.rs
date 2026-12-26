//! The organisation's handlers (milestones 6 and 7): read the bearer token, ask the engine who
//! is calling, then one [`OrganisationApi`] call, HTTP out. The engine decides
//! everything, roles included (D67).

use std::sync::Arc;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use lg_engine::organisation_api::{Caller, OpenAccount, OrgError, OrganisationApi};

use crate::org_dto::{
    AgentBody, AgentListBody, AgentRegistration, BudgetUseListBody, RailAccountBody,
    RailAccountRequest, ReceiverListBody, SignatureRequest, SigningRequestBody,
};
use crate::routes::{failure, invalid};

/// `POST /v1/rail-accounts`
pub(crate) async fn open_account<E: OrganisationApi>(
    State(engine): State<Arc<E>>,
    headers: HeaderMap,
    body: Result<Json<RailAccountRequest>, JsonRejection>,
) -> Response {
    let caller = match caller(engine.as_ref(), &headers).await {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    let Json(request) = match body {
        Ok(body) => body,
        Err(rejection) => return invalid(rejection.body_text()),
    };
    let request = OpenAccount {
        rail: request.rail,
        public_key_hex: request.public_key_hex,
    };
    match engine.open_account(&caller, request).await {
        Ok(account) => (StatusCode::CREATED, Json(RailAccountBody::from(account))).into_response(),
        Err(error) => org_failure(error),
    }
}

/// `GET /v1/rail-accounts/{rail_account_id}`
pub(crate) async fn rail_account<E: OrganisationApi>(
    State(engine): State<Arc<E>>,
    headers: HeaderMap,
    Path(rail_account_id): Path<String>,
) -> Response {
    let caller = match caller(engine.as_ref(), &headers).await {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    match engine.rail_account(&caller, &rail_account_id).await {
        Ok(account) => Json(RailAccountBody::from(account)).into_response(),
        Err(error) => org_failure(error),
    }
}

/// `GET /v1/signing-requests/{signing_request_id}`
pub(crate) async fn signing_request<E: OrganisationApi>(
    State(engine): State<Arc<E>>,
    headers: HeaderMap,
    Path(signing_request_id): Path<String>,
) -> Response {
    let caller = match caller(engine.as_ref(), &headers).await {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    match engine.signing_request(&caller, &signing_request_id).await {
        Ok(request) => Json(SigningRequestBody::from(request)).into_response(),
        Err(error) => org_failure(error),
    }
}

/// `POST /v1/signing-requests/{signing_request_id}`
pub(crate) async fn sign<E: OrganisationApi>(
    State(engine): State<Arc<E>>,
    headers: HeaderMap,
    Path(signing_request_id): Path<String>,
    body: Result<Json<SignatureRequest>, JsonRejection>,
) -> Response {
    let caller = match caller(engine.as_ref(), &headers).await {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    let Json(request) = match body {
        Ok(body) => body,
        Err(rejection) => return invalid(rejection.body_text()),
    };
    match engine
        .sign(&caller, &signing_request_id, &request.signature_hex)
        .await
    {
        Ok(request) => (
            StatusCode::ACCEPTED,
            Json(SigningRequestBody::from(request)),
        )
            .into_response(),
        Err(error) => org_failure(error),
    }
}

/// `POST /v1/rail-accounts/{rail_account_id}/accept-deposits`
pub(crate) async fn accept_deposits<E: OrganisationApi>(
    State(engine): State<Arc<E>>,
    headers: HeaderMap,
    Path(rail_account_id): Path<String>,
) -> Response {
    let caller = match caller(engine.as_ref(), &headers).await {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    match engine.accept_deposits(&caller, &rail_account_id).await {
        Ok(request) => {
            (StatusCode::CREATED, Json(SigningRequestBody::from(request))).into_response()
        }
        Err(error) => org_failure(error),
    }
}

/// `POST /v1/agents`
pub(crate) async fn register_agent<E: OrganisationApi>(
    State(engine): State<Arc<E>>,
    headers: HeaderMap,
    body: Result<Json<AgentRegistration>, JsonRejection>,
) -> Response {
    let caller = match caller(engine.as_ref(), &headers).await {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    let Json(request) = match body {
        Ok(body) => body,
        Err(rejection) => return invalid(rejection.body_text()),
    };
    match engine.register_agent(&caller, request.into()).await {
        Ok(agent) => (StatusCode::CREATED, Json(AgentBody::from(agent))).into_response(),
        Err(error) => org_failure(error),
    }
}

/// `GET /v1/agents`
pub(crate) async fn agents<E: OrganisationApi>(
    State(engine): State<Arc<E>>,
    headers: HeaderMap,
) -> Response {
    let caller = match caller(engine.as_ref(), &headers).await {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    match engine.agents(&caller).await {
        Ok(agents) => Json(AgentListBody::from(agents)).into_response(),
        Err(error) => org_failure(error),
    }
}

/// `GET /v1/agents/{agent_id}`
pub(crate) async fn agent<E: OrganisationApi>(
    State(engine): State<Arc<E>>,
    headers: HeaderMap,
    Path(agent_id): Path<String>,
) -> Response {
    let caller = match caller(engine.as_ref(), &headers).await {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    match engine.agent(&caller, &agent_id).await {
        Ok(agent) => Json(AgentBody::from(agent)).into_response(),
        Err(error) => org_failure(error),
    }
}

/// `POST /v1/agents/{agent_id}/revoke`
pub(crate) async fn revoke_agent<E: OrganisationApi>(
    State(engine): State<Arc<E>>,
    headers: HeaderMap,
    Path(agent_id): Path<String>,
) -> Response {
    let caller = match caller(engine.as_ref(), &headers).await {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    match engine.revoke_agent(&caller, &agent_id).await {
        Ok(agent) => Json(AgentBody::from(agent)).into_response(),
        Err(error) => org_failure(error),
    }
}

/// `GET /v1/agents/{agent_id}/budgets`
pub(crate) async fn budgets<E: OrganisationApi>(
    State(engine): State<Arc<E>>,
    headers: HeaderMap,
    Path(agent_id): Path<String>,
) -> Response {
    let caller = match caller(engine.as_ref(), &headers).await {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    match engine.budgets(&caller, &agent_id).await {
        Ok(budgets) => Json(BudgetUseListBody::from(budgets)).into_response(),
        Err(error) => org_failure(error),
    }
}

/// `GET /v1/receivers`
pub(crate) async fn receivers<E: OrganisationApi>(
    State(engine): State<Arc<E>>,
    headers: HeaderMap,
) -> Response {
    let caller = match caller(engine.as_ref(), &headers).await {
        Ok(caller) => caller,
        Err(response) => return response,
    };
    match engine.receivers(&caller).await {
        Ok(receivers) => Json(ReceiverListBody::from(receivers)).into_response(),
        Err(error) => org_failure(error),
    }
}

/// Who is calling, from `Authorization: Bearer …`. Checking the token is the engine's job.
async fn caller<E: OrganisationApi>(engine: &E, headers: &HeaderMap) -> Result<Caller, Response> {
    let token = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|token| !token.is_empty());
    let Some(token) = token else {
        return Err(failure(
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
            "send the API key as `Authorization: Bearer lg_live_…`".to_owned(),
        ));
    };
    engine.authenticate(token).await.map_err(org_failure)
}

fn org_failure(error: OrgError) -> Response {
    match error {
        OrgError::Unauthenticated => failure(
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
            "the API key is missing, wrong or revoked".to_owned(),
        ),
        OrgError::Forbidden => failure(
            StatusCode::FORBIDDEN,
            "forbidden",
            "only an owner may do this".to_owned(),
        ),
        OrgError::NotFound => failure(
            StatusCode::NOT_FOUND,
            "not_found",
            "no such thing in this organisation".to_owned(),
        ),
        OrgError::Conflict(detail) => failure(StatusCode::CONFLICT, "conflict", detail),
        OrgError::Invalid(detail) => invalid(detail),
        OrgError::Unavailable(_) => failure(
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "Liquid Gate can't answer right now; retry".to_owned(),
        ),
        // The detail stays inside: it may name internals. Logging arrives with lg-runtime.
        OrgError::Internal(_) => failure(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "internal error".to_owned(),
        ),
    }
}
