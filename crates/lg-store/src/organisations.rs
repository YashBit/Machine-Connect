//! Organisations and the people who act for them (BUILD_README §4; ADR 0007).
//!
//! In v0.1 an organisation is made by Liquid Gate's admin command, with its first owner
//! and its first API key in one transaction (D74). Self-serve sign-up comes with the
//! website.

use sqlx::PgConnection;

use crate::StoreError;
use crate::ids::OrganisationId;

/// Records an organisation and its first owner. Run it inside the caller's transaction,
/// with the first API key, so all three exist or none does.
pub async fn create(
    conn: &mut PgConnection,
    name: &str,
    owner_email: &str,
) -> Result<OrganisationId, StoreError> {
    let id = sqlx::query_scalar!(
        "INSERT INTO organisations (name) VALUES ($1) RETURNING id",
        name,
    )
    .fetch_one(&mut *conn)
    .await?;
    // Emails are stored lowercase (the schema's CHECK); a person is one membership.
    sqlx::query!(
        "INSERT INTO memberships (organisation_id, email, role) VALUES ($1, lower($2), 'owner')",
        id,
        owner_email,
    )
    .execute(&mut *conn)
    .await?;
    Ok(OrganisationId(id))
}
