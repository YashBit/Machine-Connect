//! Signing requests: something only the organisation can sign (ADR 0006, D68).
//!
//! A request is a submission (its id is the submission's, and the ledger command's) plus
//! what the organisation is asked to sign: the hash, everything the hash covers, a
//! sentence saying what signing does, and an expiry. Its status is the submission's,
//! read for people:
//!
//! | Submission | Request |
//! |---|---|
//! | `prepare_recorded`, before `expires_at` | `awaiting_signature` |
//! | `prepare_recorded`, after `expires_at`, or failed as expired | `expired` |
//! | `preflight`, `submitted` | `submitted` |
//! | `confirmed` | `confirmed` |
//! | `failed` | `failed`, with what the ledger said |
//!
//! What was asked never changes and is never deleted; the signature is written once
//! (triggers `signing_requests_content_fixed`, `signing_requests_signature_once`).

use std::time::Duration;

use sqlx::PgConnection;
use sqlx::types::Uuid;

use crate::StoreError;
use crate::ids::{AgentId, OrganisationId, RailAccountId, SubmissionId};
use crate::lease::millis;
use crate::submissions::{self, Advanced, Start, Step};

/// What signing does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Purpose {
    /// Create the organisation's account (Canton: its party's topology).
    OpenAccount,
    /// Let deposits arrive without a signature each (milestone 7).
    AcceptDeposits,
    /// Grant an agent (milestone 7).
    RegisterAgent,
    /// Take an agent's grant back on the ledger (milestone 7).
    RevokeAgent,
}

impl Purpose {
    /// As stored, and as the API says it.
    pub fn as_str(self) -> &'static str {
        match self {
            Purpose::OpenAccount => "open_account",
            Purpose::AcceptDeposits => "accept_deposits",
            Purpose::RegisterAgent => "register_agent",
            Purpose::RevokeAgent => "revoke_agent",
        }
    }

    fn from_db(text: &str) -> Result<Self, StoreError> {
        Ok(match text {
            "open_account" => Purpose::OpenAccount,
            "accept_deposits" => Purpose::AcceptDeposits,
            "register_agent" => Purpose::RegisterAgent,
            "revoke_agent" => Purpose::RevokeAgent,
            other => return Err(StoreError::Other(format!("{other:?} is not a purpose"))),
        })
    }
}

/// Where a request stands (the module docs say how it follows the submission).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RequestStatus {
    /// Waiting for the organisation's signature.
    AwaitingSignature,
    /// Not signed in time. Nothing was sent; ask for a new one.
    Expired,
    /// Signed and sent; the ledger's answer isn't known yet.
    Submitted,
    /// Done on the ledger.
    Confirmed,
    /// The ledger refused it. Nothing happened.
    Failed,
}

impl RequestStatus {
    /// As the API says it.
    pub fn as_str(self) -> &'static str {
        match self {
            RequestStatus::AwaitingSignature => "awaiting_signature",
            RequestStatus::Expired => "expired",
            RequestStatus::Submitted => "submitted",
            RequestStatus::Confirmed => "confirmed",
            RequestStatus::Failed => "failed",
        }
    }

    fn from_db(text: &str) -> Result<Self, StoreError> {
        Ok(match text {
            "awaiting_signature" => RequestStatus::AwaitingSignature,
            "expired" => RequestStatus::Expired,
            "submitted" => RequestStatus::Submitted,
            "confirmed" => RequestStatus::Confirmed,
            "failed" => RequestStatus::Failed,
            other => {
                return Err(StoreError::Other(format!(
                    "{other:?} is not a request status"
                )));
            }
        })
    }
}

/// A request to record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewSigningRequest<'a> {
    /// Whose.
    pub organisation: OrganisationId,
    /// The account it acts for.
    pub rail_account: RailAccountId,
    /// The agent, for an agent's grant or revocation.
    pub agent: Option<AgentId>,
    /// What signing does.
    pub purpose: Purpose,
    /// The party it acts as.
    pub party_id: &'a str,
    /// What signing does, in a sentence.
    pub summary: &'a str,
    /// What the organisation signs.
    pub hash: &'a [u8],
    /// Everything the hash covers, as the ledger gave it (base64).
    pub content: &'a [String],
    /// For a prepared transaction: its hashing scheme. `None` for a topology.
    pub hashing_scheme_version: Option<&'a str>,
    /// How long it may wait for a signature.
    pub ttl: Duration,
}

/// A request as stored, with its status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SigningRequest {
    /// The request, the submission and the ledger command.
    pub id: SubmissionId,
    /// Whose.
    pub organisation: OrganisationId,
    /// The account it acts for.
    pub rail_account: RailAccountId,
    /// The agent, for an agent's grant or revocation.
    pub agent: Option<AgentId>,
    /// What signing does.
    pub purpose: Purpose,
    /// Where it stands.
    pub status: RequestStatus,
    /// The party it acts as.
    pub party_id: String,
    /// What signing does, in a sentence.
    pub summary: String,
    /// What the organisation signs.
    pub hash: Vec<u8>,
    /// Everything the hash covers.
    pub content: Vec<String>,
    /// For a prepared transaction: its hashing scheme.
    pub hashing_scheme_version: Option<String>,
    /// When it expires, RFC 3339 in UTC.
    pub expires_at: String,
    /// When failed: what the ledger said.
    pub failure: Option<String>,
    /// The organisation's signature, once given.
    pub signature: Option<Vec<u8>>,
    /// The account's key: the one that must have signed.
    pub public_key: Option<Vec<u8>>,
    /// True when no worker holds the submission now: its lease ran out, or it never had
    /// one.
    pub lease_free: bool,
    /// Once sent: where the ledger was just before (the write-ahead).
    pub offset_lower_bound: Option<i64>,
}

/// Records a request together with its submission: for a proposal the ledger makes
/// without a command id (a topology). Run it inside the caller's transaction.
pub async fn create(
    conn: &mut PgConnection,
    request: &NewSigningRequest<'_>,
) -> Result<SubmissionId, StoreError> {
    let id = submissions::create(
        &mut *conn,
        request.organisation,
        request.purpose.as_str(),
        Start::Prepare,
        None,
    )
    .await?;
    record(conn, id, request).await?;
    Ok(id)
}

/// Records a request for the submission `id`, which is still `prepare_allowed`: it is
/// prepared with the hash (the prepare guard), and what is to be signed is kept. A
/// prepared transaction covers its command id, so its submission exists before the
/// ledger prepares it. Run it inside the caller's transaction.
pub async fn record(
    conn: &mut PgConnection,
    id: SubmissionId,
    request: &NewSigningRequest<'_>,
) -> Result<(), StoreError> {
    let organisation = request.organisation;
    let prepared = Step::Prepared {
        prepared_hash: request.hash,
    };
    match submissions::advance(&mut *conn, organisation, id, prepared, None).await? {
        Advanced::Moved => {}
        other => {
            return Err(StoreError::Other(format!(
                "a new submission didn't take its hash: {other:?}"
            )));
        }
    }
    sqlx::query!(
        "INSERT INTO signing_requests (id, organisation_id, rail, rail_account_id, agent_id,
                                       purpose, party_id, summary, hash, content,
                                       hashing_scheme_version, expires_at)
         VALUES ($1, $2, 'canton', $3, $4, $5, $6, $7, $8, $9, $10,
                 now() + $11::bigint * interval '1 millisecond')",
        id.0,
        organisation.0,
        request.rail_account.0,
        request.agent.map(|agent| agent.0),
        request.purpose.as_str(),
        request.party_id,
        request.summary,
        request.hash,
        request.content,
        request.hashing_scheme_version,
        millis(request.ttl),
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// One of the organisation's requests. `None` for another organisation's.
pub async fn get(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    id: SubmissionId,
) -> Result<Option<SigningRequest>, StoreError> {
    let row = sqlx::query!(
        r##"SELECT r.id, r.organisation_id, r.rail_account_id, r.agent_id, r.purpose,
                   r.party_id, r.summary, r.hash, r.content, r.hashing_scheme_version,
                   to_char(r.expires_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"')
                       AS "expires_at!",
                   CASE s.status
                       WHEN 'prepare_recorded' THEN
                           CASE WHEN r.expires_at > now() THEN 'awaiting_signature'
                                ELSE 'expired' END
                       WHEN 'preflight' THEN 'submitted'
                       WHEN 'submitted' THEN 'submitted'
                       WHEN 'confirmed' THEN 'confirmed'
                       ELSE CASE WHEN s.detail ->> 'failure' = 'expired' THEN 'expired'
                                 ELSE 'failed' END
                   END AS "status!",
                   CASE WHEN s.status = 'failed' THEN s.detail ->> 'failure' END AS "failure?",
                   r.signature, a.public_key,
                   (s.lease_until IS NULL OR s.lease_until < now()) AS "lease_free!",
                   s.offset_lower_bound
            FROM signing_requests AS r
            JOIN submissions AS s ON s.organisation_id = r.organisation_id AND s.id = r.id
            JOIN rail_accounts AS a
              ON a.organisation_id = r.organisation_id AND a.id = r.rail_account_id
            WHERE r.organisation_id = $1 AND r.id = $2"##,
        organisation.0,
        id.0,
    )
    .fetch_optional(conn)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    Ok(Some(SigningRequest {
        id: SubmissionId(row.id),
        organisation: OrganisationId(row.organisation_id),
        rail_account: RailAccountId(row.rail_account_id),
        agent: row.agent_id.map(AgentId),
        purpose: Purpose::from_db(&row.purpose)?,
        status: RequestStatus::from_db(&row.status)?,
        party_id: row.party_id,
        summary: row.summary,
        hash: row.hash,
        content: row.content,
        hashing_scheme_version: row.hashing_scheme_version,
        expires_at: row.expires_at,
        failure: row.failure,
        signature: row.signature,
        public_key: row.public_key,
        lease_free: row.lease_free,
        offset_lower_bound: row.offset_lower_bound,
    }))
}

/// The newest request with `purpose` for the account, if any.
pub async fn latest_for_account(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    account: RailAccountId,
    purpose: Purpose,
) -> Result<Option<SigningRequest>, StoreError> {
    let id: Option<Uuid> = sqlx::query_scalar!(
        "SELECT id FROM signing_requests
         WHERE organisation_id = $1 AND rail_account_id = $2 AND purpose = $3
         ORDER BY created_at DESC, id DESC
         LIMIT 1",
        organisation.0,
        account.0,
        purpose.as_str(),
    )
    .fetch_optional(&mut *conn)
    .await?;
    match id {
        Some(id) => get(conn, organisation, SubmissionId(id)).await,
        None => Ok(None),
    }
}

/// The newest request with `purpose` for the agent, if any.
pub async fn latest_for_agent(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    agent: AgentId,
    purpose: Purpose,
) -> Result<Option<SigningRequest>, StoreError> {
    let id: Option<Uuid> = sqlx::query_scalar!(
        "SELECT id FROM signing_requests
         WHERE organisation_id = $1 AND agent_id = $2 AND purpose = $3
         ORDER BY created_at DESC, id DESC
         LIMIT 1",
        organisation.0,
        agent.0,
        purpose.as_str(),
    )
    .fetch_optional(&mut *conn)
    .await?;
    match id {
        Some(id) => get(conn, organisation, SubmissionId(id)).await,
        None => Ok(None),
    }
}

/// Up to `limit` requests that were signed and sent, whose outcome isn't known, and that
/// no one holds now: what a worker finishes when no one asks (D76).
pub async fn unsettled(
    conn: &mut PgConnection,
    limit: i64,
) -> Result<Vec<(OrganisationId, SubmissionId)>, StoreError> {
    let rows = sqlx::query!(
        "SELECT r.organisation_id, r.id FROM signing_requests r
         JOIN submissions s ON s.id = r.id
         WHERE s.status IN ('preflight', 'submitted')
           AND (s.lease_until IS NULL OR s.lease_until < now())
         ORDER BY s.lease_until NULLS FIRST, r.id
         LIMIT $1",
        limit,
    )
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| (OrganisationId(row.organisation_id), SubmissionId(row.id)))
        .collect())
}

/// Keeps the organisation's signature. `false`: it already has one, and nothing changed.
pub async fn record_signature(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    id: SubmissionId,
    signature: &[u8; 64],
) -> Result<bool, StoreError> {
    let done = sqlx::query!(
        "UPDATE signing_requests SET signature = $3
         WHERE organisation_id = $1 AND id = $2 AND signature IS NULL",
        organisation.0,
        id.0,
        &signature[..],
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}
