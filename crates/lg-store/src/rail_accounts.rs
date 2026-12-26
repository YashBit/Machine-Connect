//! The organisation's account on a rail (BUILD_README §4; ADR 0006): on Canton, its
//! external party, controlled only by its own key.
//!
//! `pending` until the ledger confirms the party, then `active`; `failed` if it never
//! will, after which the organisation may open another (the one-live-account rule ignores
//! failed rows).

use sqlx::PgConnection;

use crate::StoreError;
use crate::ids::{OrganisationId, RailAccountId};

/// Where an account stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountStatus {
    /// Waiting for the ledger.
    Pending,
    /// On the ledger.
    Active,
    /// Never will be. Another may be opened.
    Failed,
}

impl AccountStatus {
    /// As stored, and as the API says it.
    pub fn as_str(self) -> &'static str {
        match self {
            AccountStatus::Pending => "pending",
            AccountStatus::Active => "active",
            AccountStatus::Failed => "failed",
        }
    }

    fn from_db(text: &str) -> Result<Self, StoreError> {
        match text {
            "pending" => Ok(AccountStatus::Pending),
            "active" => Ok(AccountStatus::Active),
            "failed" => Ok(AccountStatus::Failed),
            other => Err(StoreError::Other(format!(
                "{other:?} is not an account status"
            ))),
        }
    }
}

/// An account as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RailAccount {
    /// The account.
    pub id: RailAccountId,
    /// Whose.
    pub organisation: OrganisationId,
    /// `canton` (or `arc`, later).
    pub rail: String,
    /// The account's id on the ledger: on Canton, the party id.
    pub ledger_ref: String,
    /// Where it stands.
    pub status: AccountStatus,
    /// The organisation's Ed25519 key, which controls it.
    pub public_key: Option<Vec<u8>>,
    /// Whether deposits arrive without a signature each, as last seen on the ledger.
    pub accepts_deposits: bool,
}

/// Records a new account, `pending`. Refused by `rail_accounts_one_per_rail`
/// ([`crate::constraint::RAIL_ACCOUNT_LIVE`]) when the organisation already has a live
/// one on this rail.
pub async fn open(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    rail: &str,
    ledger_ref: &str,
    public_key: &[u8; 32],
) -> Result<RailAccountId, StoreError> {
    let id = sqlx::query_scalar!(
        "INSERT INTO rail_accounts (organisation_id, rail, ledger_ref, public_key)
         VALUES ($1, $2, $3, $4)
         RETURNING id",
        organisation.0,
        rail,
        ledger_ref,
        &public_key[..],
    )
    .fetch_one(conn)
    .await?;
    Ok(RailAccountId(id))
}

/// One of the organisation's accounts.
pub async fn get(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    id: RailAccountId,
) -> Result<Option<RailAccount>, StoreError> {
    let row = sqlx::query!(
        "SELECT id, organisation_id, rail, ledger_ref, status, public_key, accepts_deposits
         FROM rail_accounts
         WHERE organisation_id = $1 AND id = $2",
        organisation.0,
        id.0,
    )
    .fetch_optional(conn)
    .await?;
    row.map(|row| {
        Ok(RailAccount {
            id: RailAccountId(row.id),
            organisation: OrganisationId(row.organisation_id),
            rail: row.rail,
            ledger_ref: row.ledger_ref,
            status: AccountStatus::from_db(&row.status)?,
            public_key: row.public_key,
            accepts_deposits: row.accepts_deposits,
        })
    })
    .transpose()
}

/// The organisation's live (not failed) account on `rail`, if any.
pub async fn live(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    rail: &str,
) -> Result<Option<RailAccount>, StoreError> {
    let id = sqlx::query_scalar!(
        "SELECT id FROM rail_accounts
         WHERE organisation_id = $1 AND rail = $2 AND status <> 'failed'",
        organisation.0,
        rail,
    )
    .fetch_optional(&mut *conn)
    .await?;
    match id {
        Some(id) => get(conn, organisation, RailAccountId(id)).await,
        None => Ok(None),
    }
}

/// `pending → active`. `false`: it wasn't pending.
pub async fn activate(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    id: RailAccountId,
) -> Result<bool, StoreError> {
    let done = sqlx::query!(
        "UPDATE rail_accounts SET status = 'active'
         WHERE organisation_id = $1 AND id = $2 AND status = 'pending'",
        organisation.0,
        id.0,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// `pending → failed`. `false`: it wasn't pending.
pub async fn fail(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    id: RailAccountId,
) -> Result<bool, StoreError> {
    let done = sqlx::query!(
        "UPDATE rail_accounts SET status = 'failed'
         WHERE organisation_id = $1 AND id = $2 AND status = 'pending'",
        organisation.0,
        id.0,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Records that deposits arrive in the account without a signature each.
pub async fn deposits_accepted(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    id: RailAccountId,
) -> Result<(), StoreError> {
    sqlx::query!(
        "UPDATE rail_accounts SET accepts_deposits = true
         WHERE organisation_id = $1 AND id = $2",
        organisation.0,
        id.0,
    )
    .execute(conn)
    .await?;
    Ok(())
}
