//! The agent's request nonces (`lg/request/v1`; ADR 0008, D97). A request is fresh only
//! while its timestamp is near the database's clock (rule 8), and each nonce is accepted
//! once per agent (`request_nonces_once`).

use sqlx::PgConnection;

use crate::StoreError;
use crate::ids::{AgentId, OrganisationId};

/// Spends `nonce` for `agent` when `timestamp` (seconds since the epoch) is within
/// `window_seconds` of the database's clock, either way, and the nonce is new. The nonce
/// is kept until the timestamp's window ends: after that no request carrying it is fresh,
/// so it can be cleaned up. `false`: stale or used before; nothing was written.
pub async fn spend(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    agent: AgentId,
    nonce: &str,
    timestamp: i64,
    window_seconds: i64,
) -> Result<bool, StoreError> {
    let done = sqlx::query!(
        "INSERT INTO request_nonces (organisation_id, agent_id, nonce, expires_at)
         SELECT $1::uuid, $2::uuid, $3::text, to_timestamp($4::bigint + $5::bigint)
         WHERE abs(extract(epoch FROM now()) - $4::bigint) <= $5::bigint
         ON CONFLICT ON CONSTRAINT request_nonces_once DO NOTHING",
        organisation.0,
        agent.0,
        nonce,
        timestamp,
        window_seconds,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}
