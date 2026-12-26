//! The organisation's JSON bodies, exactly as `spec/api.openapi.json` shows them. Unknown
//! fields are refused; fields with no value are left out, never sent as `null`.

use lg_engine::organisation_api::{
    AgentView, BudgetRequest, BudgetView, RailAccountView, ReceiverView, RegisterAgent,
    SigningContent, SigningRequestView,
};
use serde::{Deserialize, Serialize};

/// `POST /v1/rail-accounts` body.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RailAccountRequest {
    pub(crate) rail: String,
    pub(crate) public_key_hex: String,
}

/// `POST /v1/signing-requests/{id}` body: only the signature (D69).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SignatureRequest {
    pub(crate) signature_hex: String,
}

/// An account.
#[derive(Debug, Serialize)]
pub(crate) struct RailAccountBody {
    rail_account_id: String,
    rail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    party_id: Option<String>,
    status: &'static str,
    accepts_deposits: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    signing_request: Option<SigningRequestBody>,
}

impl From<RailAccountView> for RailAccountBody {
    fn from(account: RailAccountView) -> Self {
        RailAccountBody {
            rail_account_id: account.rail_account_id,
            rail: account.rail,
            party_id: account.party_id,
            status: account.status.as_str(),
            accepts_deposits: account.accepts_deposits,
            signing_request: account.signing_request.map(SigningRequestBody::from),
        }
    }
}

/// A signing request, with everything it asks to sign (D68).
#[derive(Debug, Serialize)]
pub(crate) struct SigningRequestBody {
    signing_request_id: String,
    purpose: &'static str,
    status: &'static str,
    rail_account_id: String,
    party_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent_id: Option<String>,
    summary: String,
    algorithm: &'static str,
    hash_hex: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    topology_transactions_b64: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prepared_transaction_b64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hashing_scheme_version: Option<String>,
    expires_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure: Option<String>,
}

impl From<SigningRequestView> for SigningRequestBody {
    fn from(request: SigningRequestView) -> Self {
        let (topology, prepared, scheme) = match request.content {
            SigningContent::Topology { transactions_b64 } => (Some(transactions_b64), None, None),
            SigningContent::PreparedTransaction {
                prepared_transaction_b64,
                hashing_scheme_version,
            } => (
                None,
                Some(prepared_transaction_b64),
                Some(hashing_scheme_version),
            ),
        };
        SigningRequestBody {
            signing_request_id: request.signing_request_id,
            purpose: request.purpose.as_str(),
            status: request.status.as_str(),
            rail_account_id: request.rail_account_id,
            party_id: request.party_id,
            agent_id: request.agent_id,
            summary: request.summary,
            algorithm: "ed25519",
            hash_hex: request.hash_hex,
            topology_transactions_b64: topology,
            prepared_transaction_b64: prepared,
            hashing_scheme_version: scheme,
            expires_at: request.expires_at,
            failure: request.failure,
        }
    }
}

/// `POST /v1/agents` body.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AgentRegistration {
    name: String,
    rail: String,
    agent_public_key_der_hex: String,
    budgets: Vec<BudgetBody>,
    receivers: Vec<ReceiverBody>,
    max_expiry_seconds: Option<u32>,
}

/// One instrument's limits, as sent.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BudgetBody {
    instrument: String,
    per_payment: String,
    daily: String,
    max_fee: String,
    duplicate_window_seconds: Option<u32>,
}

/// An approved receiver: sent with a registration, and shown in the allowlist.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ReceiverBody {
    label: String,
    rail: String,
    address: String,
}

impl From<AgentRegistration> for RegisterAgent {
    fn from(body: AgentRegistration) -> Self {
        RegisterAgent {
            name: body.name,
            rail: body.rail,
            agent_public_key_der_hex: body.agent_public_key_der_hex,
            budgets: body
                .budgets
                .into_iter()
                .map(|budget| BudgetRequest {
                    instrument: budget.instrument,
                    per_payment: budget.per_payment,
                    daily: budget.daily,
                    max_fee: budget.max_fee,
                    duplicate_window_seconds: budget.duplicate_window_seconds,
                })
                .collect(),
            receivers: body
                .receivers
                .into_iter()
                .map(|receiver| ReceiverView {
                    label: receiver.label,
                    rail: receiver.rail,
                    address: receiver.address,
                })
                .collect(),
            max_expiry_seconds: body.max_expiry_seconds,
        }
    }
}

/// An agent.
#[derive(Debug, Serialize)]
pub(crate) struct AgentBody {
    agent_id: String,
    name: String,
    rail: String,
    status: &'static str,
    registration_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    signing_request: Option<SigningRequestBody>,
}

impl From<AgentView> for AgentBody {
    fn from(agent: AgentView) -> Self {
        AgentBody {
            agent_id: agent.agent_id,
            name: agent.name,
            rail: agent.rail,
            status: agent.status.as_str(),
            registration_id: agent.registration_id,
            signing_request: agent.signing_request.map(SigningRequestBody::from),
        }
    }
}

/// `GET /v1/agents` body.
#[derive(Debug, Serialize)]
pub(crate) struct AgentListBody {
    agents: Vec<AgentBody>,
}

impl From<Vec<AgentView>> for AgentListBody {
    fn from(agents: Vec<AgentView>) -> Self {
        AgentListBody {
            agents: agents.into_iter().map(AgentBody::from).collect(),
        }
    }
}

/// One budget with its rolling day.
#[derive(Debug, Serialize)]
struct BudgetUseBody {
    instrument: String,
    per_payment: String,
    daily: String,
    max_fee: String,
    used_last_24h: String,
    left_now: String,
}

/// `GET /v1/agents/{agent_id}/budgets` body.
#[derive(Debug, Serialize)]
pub(crate) struct BudgetUseListBody {
    budgets: Vec<BudgetUseBody>,
}

impl From<Vec<BudgetView>> for BudgetUseListBody {
    fn from(budgets: Vec<BudgetView>) -> Self {
        BudgetUseListBody {
            budgets: budgets
                .into_iter()
                .map(|budget| BudgetUseBody {
                    instrument: budget.instrument,
                    per_payment: budget.per_payment,
                    daily: budget.daily,
                    max_fee: budget.max_fee,
                    used_last_24h: budget.used_last_24h,
                    left_now: budget.left_now,
                })
                .collect(),
        }
    }
}

/// `GET /v1/receivers` body.
#[derive(Debug, Serialize)]
pub(crate) struct ReceiverListBody {
    receivers: Vec<ReceiverBody>,
}

impl From<Vec<ReceiverView>> for ReceiverListBody {
    fn from(receivers: Vec<ReceiverView>) -> Self {
        ReceiverListBody {
            receivers: receivers
                .into_iter()
                .map(|receiver| ReceiverBody {
                    label: receiver.label,
                    rail: receiver.rail,
                    address: receiver.address,
                })
                .collect(),
        }
    }
}
