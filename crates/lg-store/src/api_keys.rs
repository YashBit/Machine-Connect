//! API keys: the organisation's software's credential (BUILD_README §2 "API key"; D78).
//!
//! Only an HMAC-SHA-256 of a key is stored, under a pepper kept outside the database
//! (`pepper_version` says which). Making the key and its HMAC is `lg-engine`'s job; this
//! module stores and finds them.

use sqlx::PgConnection;

use crate::StoreError;
use crate::ids::{ApiKeyId, OrganisationId};

/// A key to record: its HMAC, never the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewApiKey<'a> {
    /// Whose key.
    pub organisation: OrganisationId,
    /// `live` or `test`.
    pub mode: &'a str,
    /// HMAC-SHA-256 of the key under the pepper.
    pub key_hmac: &'a [u8; 32],
    /// Which pepper.
    pub pepper_version: i16,
    /// What the organisation calls it.
    pub label: &'a str,
}

/// A key that may be used now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveKey {
    /// The key's row.
    pub id: ApiKeyId,
    /// Whose key.
    pub organisation: OrganisationId,
    /// `live` or `test`.
    pub mode: String,
}

/// Records a key.
pub async fn insert(conn: &mut PgConnection, key: &NewApiKey<'_>) -> Result<ApiKeyId, StoreError> {
    let id = sqlx::query_scalar!(
        "INSERT INTO api_keys (organisation_id, mode, key_hmac, pepper_version, label)
         VALUES ($1, $2, $3, $4, $5)
         RETURNING id",
        key.organisation.0,
        key.mode,
        &key.key_hmac[..],
        key.pepper_version,
        key.label,
    )
    .fetch_one(conn)
    .await?;
    Ok(ApiKeyId(id))
}

/// The key whose HMAC is `key_hmac`, if it isn't revoked.
pub async fn find_live(
    conn: &mut PgConnection,
    key_hmac: &[u8; 32],
) -> Result<Option<LiveKey>, StoreError> {
    let row = sqlx::query!(
        "SELECT id, organisation_id, mode FROM api_keys
         WHERE key_hmac = $1 AND revoked_at IS NULL",
        &key_hmac[..],
    )
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|row| LiveKey {
        id: ApiKeyId(row.id),
        organisation: OrganisationId(row.organisation_id),
        mode: row.mode,
    }))
}

/// Revokes a key at once. `false`: no such key, or already revoked.
pub async fn revoke(conn: &mut PgConnection, id: ApiKeyId) -> Result<bool, StoreError> {
    let done = sqlx::query!(
        "UPDATE api_keys SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL",
        id.0,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}
