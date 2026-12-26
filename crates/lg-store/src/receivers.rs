//! The organisation's approved receivers (BUILD_README §2 "Rail selection", §4): the
//! allowlist every payment is checked against. A label names one address on a rail, and
//! an address has one label, so the name the model uses can't mean two things.

use sqlx::PgConnection;

use crate::ids::OrganisationId;
use crate::{StoreError, constraint};

/// An approved receiver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receiver {
    /// What the model calls it.
    pub label: String,
    /// `canton`.
    pub rail: String,
    /// Its address on the rail: a party id.
    pub address: String,
}

/// What [`allow`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Allowed {
    /// The receiver is on the allowlist, now or already.
    Done,
    /// The address is there under another label, which is this one.
    KnownAs(String),
    /// The label already names another address.
    LabelTaken,
}

/// Puts a receiver on the organisation's allowlist. One that was removed comes back
/// under the label given now. Run it inside the caller's transaction, and roll back
/// unless it answers [`Allowed::Done`].
pub async fn allow(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    receiver: &Receiver,
) -> Result<Allowed, StoreError> {
    let stored = sqlx::query_scalar!(
        "INSERT INTO receivers AS r (organisation_id, rail, address, label)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT ON CONSTRAINT receivers_address DO UPDATE
             SET label = CASE WHEN r.removed_at IS NULL THEN r.label ELSE EXCLUDED.label END,
                 removed_at = NULL
         RETURNING label",
        organisation.0,
        receiver.rail,
        receiver.address,
        receiver.label,
    )
    .fetch_one(conn)
    .await
    .map_err(StoreError::from);
    match stored {
        Ok(label) if label == receiver.label => Ok(Allowed::Done),
        Ok(label) => Ok(Allowed::KnownAs(label)),
        Err(error) if error.refused_by(constraint::RECEIVER_LABEL) => Ok(Allowed::LabelTaken),
        Err(error) => Err(error),
    }
}

/// The organisation's allowlist, by label.
pub async fn list(
    conn: &mut PgConnection,
    organisation: OrganisationId,
) -> Result<Vec<Receiver>, StoreError> {
    Ok(sqlx::query_as!(
        Receiver,
        "SELECT label, rail, address FROM receivers
         WHERE organisation_id = $1 AND removed_at IS NULL
         ORDER BY rail, label",
        organisation.0,
    )
    .fetch_all(conn)
    .await?)
}
