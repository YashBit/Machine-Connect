//! Agents and the delegation each holds on a rail (BUILD_README §4; ADR 0010).
//!
//! An agent is registered with one delegation, both waiting for the organisation's
//! signature: agent `pending`, delegation `prepared`. Once the delegation is on the
//! ledger both are `active`. Revoking ends the agent at once; its delegation is
//! `archived` when the ledger no longer has it. Both state machines are the schema's
//! (`agents_status_moves`, `delegations_status_moves`).

use sqlx::PgConnection;

use crate::StoreError;
use crate::ids::{AgentId, DelegationId, OrganisationId, RailAccountId};

/// Where an agent stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentStatus {
    /// Its delegation isn't on the ledger yet: it can't pay.
    Pending,
    /// It can pay.
    Active,
    /// It can't pay any more, and never will.
    Revoked,
}

impl AgentStatus {
    /// As stored, and as the API says it.
    pub fn as_str(self) -> &'static str {
        match self {
            AgentStatus::Pending => "pending",
            AgentStatus::Active => "active",
            AgentStatus::Revoked => "revoked",
        }
    }

    pub(crate) fn from_db(text: &str) -> Result<Self, StoreError> {
        match text {
            "pending" => Ok(AgentStatus::Pending),
            "active" => Ok(AgentStatus::Active),
            "revoked" => Ok(AgentStatus::Revoked),
            other => Err(StoreError::Other(format!(
                "{other:?} is not an agent status"
            ))),
        }
    }
}

/// Where a delegation stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelegationStatus {
    /// Waiting for the organisation's signature, or for the ledger.
    Prepared,
    /// On the ledger.
    Active,
    /// Gone from the ledger, or never got there.
    Archived,
}

impl DelegationStatus {
    pub(crate) fn from_db(text: &str) -> Result<Self, StoreError> {
        match text {
            "prepared" => Ok(DelegationStatus::Prepared),
            "active" => Ok(DelegationStatus::Active),
            "archived" => Ok(DelegationStatus::Archived),
            other => Err(StoreError::Other(format!(
                "{other:?} is not a delegation status"
            ))),
        }
    }
}

/// An agent to register, with its delegation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewAgent<'a> {
    /// Whose.
    pub organisation: OrganisationId,
    /// What the organisation calls it.
    pub name: &'a str,
    /// The longest a payment it signs may stay valid, in seconds.
    pub max_expiry_seconds: i32,
    /// The rail its delegation is on.
    pub rail: &'a str,
    /// The account it pays from.
    pub account: RailAccountId,
    /// What its signatures are bound to: made for this registration, never reused.
    pub registration_id: &'a str,
    /// Who submits its payments (Canton: the provider party).
    pub provider: &'a str,
    /// Its public key.
    pub agent_key: &'a str,
}

/// An agent as stored, with its newest delegation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    /// The agent.
    pub id: AgentId,
    /// What the organisation calls it.
    pub name: String,
    /// Where it stands.
    pub status: AgentStatus,
    /// The rail its delegation is on.
    pub rail: String,
    /// The account it pays from.
    pub account: RailAccountId,
    /// Its delegation.
    pub delegation: DelegationId,
    /// Where that stands.
    pub delegation_status: DelegationStatus,
    /// What its signatures are bound to.
    pub registration_id: String,
}

/// Records an agent and its delegation, both waiting. Run it inside the caller's
/// transaction. Refused by [`crate::constraint::DELEGATION_LIVE_KEY`] when the key
/// already has a live delegation in this organisation.
pub async fn register(
    conn: &mut PgConnection,
    agent: &NewAgent<'_>,
) -> Result<AgentId, StoreError> {
    let id = sqlx::query_scalar!(
        "INSERT INTO agents (organisation_id, name, max_expiry_seconds)
         VALUES ($1, $2, $3) RETURNING id",
        agent.organisation.0,
        agent.name,
        agent.max_expiry_seconds,
    )
    .fetch_one(&mut *conn)
    .await?;
    sqlx::query!(
        "INSERT INTO delegations (organisation_id, agent_id, rail, rail_account_id,
                                  registration_id, provider, agent_key)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
        agent.organisation.0,
        id,
        agent.rail,
        agent.account.0,
        agent.registration_id,
        agent.provider,
        agent.agent_key,
    )
    .execute(conn)
    .await?;
    Ok(AgentId(id))
}

/// The organisation's agents, oldest first; only `agent`, when given.
async fn read(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    agent: Option<AgentId>,
) -> Result<Vec<Agent>, StoreError> {
    let rows = sqlx::query!(
        r#"SELECT a.id, a.name, a.status, d.rail, d.rail_account_id, d.id AS delegation_id,
                  d.status AS delegation_status, d.registration_id
           FROM agents a
           JOIN LATERAL (
               SELECT * FROM delegations
               WHERE organisation_id = a.organisation_id AND agent_id = a.id
               ORDER BY created_at DESC, id DESC
               LIMIT 1) AS d ON true
           WHERE a.organisation_id = $1 AND ($2::uuid IS NULL OR a.id = $2)
           ORDER BY a.id"#,
        organisation.0,
        agent.map(|agent| agent.0),
    )
    .fetch_all(conn)
    .await?;
    rows.into_iter()
        .map(|row| {
            Ok(Agent {
                id: AgentId(row.id),
                name: row.name,
                status: AgentStatus::from_db(&row.status)?,
                rail: row.rail,
                account: RailAccountId(row.rail_account_id),
                delegation: DelegationId(row.delegation_id),
                delegation_status: DelegationStatus::from_db(&row.delegation_status)?,
                registration_id: row.registration_id,
            })
        })
        .collect()
}

/// One of the organisation's agents.
pub async fn get(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    id: AgentId,
) -> Result<Option<Agent>, StoreError> {
    Ok(read(conn, organisation, Some(id)).await?.pop())
}

/// All of the organisation's agents, oldest first.
pub async fn list(
    conn: &mut PgConnection,
    organisation: OrganisationId,
) -> Result<Vec<Agent>, StoreError> {
    read(conn, organisation, None).await
}

/// The organisation's agent whose live delegation on `rail` has this key, if any.
pub async fn live_by_key(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    rail: &str,
    agent_key: &str,
) -> Result<Option<Agent>, StoreError> {
    let id = sqlx::query_scalar!(
        "SELECT agent_id FROM delegations
         WHERE organisation_id = $1 AND rail = $2 AND agent_key = $3 AND status <> 'archived'",
        organisation.0,
        rail,
        agent_key,
    )
    .fetch_optional(&mut *conn)
    .await?;
    match id {
        Some(id) => get(conn, organisation, AgentId(id)).await,
        None => Ok(None),
    }
}

/// The delegation is on the ledger: `prepared → active`, and the agent
/// `pending → active`. An agent revoked meanwhile stays revoked.
pub async fn activate(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    id: AgentId,
) -> Result<(), StoreError> {
    sqlx::query!(
        "UPDATE delegations SET status = 'active'
         WHERE organisation_id = $1 AND agent_id = $2 AND status = 'prepared'",
        organisation.0,
        id.0,
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "UPDATE agents SET status = 'active'
         WHERE organisation_id = $1 AND id = $2 AND status = 'pending'",
        organisation.0,
        id.0,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Ends the agent: `pending | active → revoked`. Admission refuses its payments from
/// this moment. `false`: it was already revoked, or isn't this organisation's.
pub async fn revoke(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    id: AgentId,
) -> Result<bool, StoreError> {
    // The delegation's lock is admission's (D89): a payment being admitted now finishes
    // first, and the next one sees the revocation.
    sqlx::query!(
        "SELECT id FROM delegations WHERE organisation_id = $1 AND agent_id = $2
         ORDER BY id FOR UPDATE",
        organisation.0,
        id.0,
    )
    .fetch_all(&mut *conn)
    .await?;
    let done = sqlx::query!(
        "UPDATE agents SET status = 'revoked', revoked_at = now()
         WHERE organisation_id = $1 AND id = $2 AND status <> 'revoked'",
        organisation.0,
        id.0,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// The agent's delegation is not on the ledger any more, or never will be:
/// `prepared | active → archived`.
pub async fn archive_delegation(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    id: AgentId,
) -> Result<bool, StoreError> {
    let done = sqlx::query!(
        "UPDATE delegations SET status = 'archived'
         WHERE organisation_id = $1 AND agent_id = $2 AND status <> 'archived'",
        organisation.0,
        id.0,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Records the delegation as the ledger shows it now: its current contract, and its
/// nonce, which never goes back.
pub async fn observe_delegation(
    conn: &mut PgConnection,
    id: DelegationId,
    contract: &str,
    nonce: i64,
) -> Result<(), StoreError> {
    sqlx::query!(
        "UPDATE delegations SET contract_ref = $2, ledger_nonce = GREATEST(ledger_nonce, $3)
         WHERE id = $1",
        id.0,
        contract,
        nonce,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Moves the delegation's nonce on to `next`, never back. Run it in the transaction that
/// marks the intents executed (D90): admission gives out the next nonce from it.
pub async fn advance_nonce(
    conn: &mut PgConnection,
    id: DelegationId,
    next: i64,
) -> Result<(), StoreError> {
    sqlx::query!(
        "UPDATE delegations SET ledger_nonce = GREATEST(ledger_nonce, $2) WHERE id = $1",
        id.0,
        next,
    )
    .execute(conn)
    .await?;
    Ok(())
}
