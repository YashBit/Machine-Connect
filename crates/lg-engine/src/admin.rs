//! What Liquid Gate's operators do from the command line in v0.1 (D74): make an
//! organisation with its first owner and API key, make another key, revoke one, list an
//! instrument. The website's self-serve sign-up and key routes come later.

use std::fmt;

use lg_core::canton_v3::Instrument;
use lg_store::api_keys::{self, NewApiKey};
use lg_store::ids::{ApiKeyId, OrganisationId};
use lg_store::{PgPool, StoreError, Uuid, constraint, instruments, organisations};
use thiserror::Error;

use crate::keys::{self, KeyError, KeyMode, Pepper};

/// Why an admin command did nothing.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AdminError {
    /// The input is wrong. Says what.
    #[error("{0}")]
    Invalid(String),
    /// The database refused or was away. Nothing was written.
    #[error("database: {0}")]
    Store(String),
    /// No key could be made.
    #[error(transparent)]
    Key(#[from] KeyError),
}

/// A key just made, with whose it is. The key is shown once and stored nowhere.
#[derive(Clone, PartialEq, Eq)]
pub struct IssuedKey {
    /// The organisation.
    pub organisation_id: String,
    /// The key's row, for revoking it later.
    pub api_key_id: String,
    /// The key itself.
    pub api_key: String,
}

impl fmt::Debug for IssuedKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IssuedKey")
            .field("organisation_id", &self.organisation_id)
            .field("api_key_id", &self.api_key_id)
            .field("api_key", &"<hidden>")
            .finish()
    }
}

/// Makes an organisation, its first owner and its first API key, all or nothing.
pub async fn create_organisation(
    pool: &PgPool,
    pepper: &Pepper,
    name: &str,
    owner_email: &str,
    mode: KeyMode,
) -> Result<IssuedKey, AdminError> {
    let name = name.trim();
    if name.is_empty() || name.len() > 200 {
        return Err(AdminError::Invalid("a name is 1 to 200 bytes".to_owned()));
    }
    let email = owner_email.trim();
    if !(3..=320).contains(&email.len()) || !email.contains('@') {
        return Err(AdminError::Invalid(
            "the owner's email looks wrong".to_owned(),
        ));
    }
    let minted = keys::mint(mode, pepper)?;
    let mut tx = pool.begin().await.map_err(store)?;
    let organisation = organisations::create(&mut tx, name, email)
        .await
        .map_err(store)?;
    let key = insert_key(
        &mut tx,
        organisation,
        mode,
        &minted.hmac,
        pepper,
        "first key",
    )
    .await?;
    tx.commit().await.map_err(store)?;
    Ok(IssuedKey {
        organisation_id: organisation.0.to_string(),
        api_key_id: key.0.to_string(),
        api_key: minted.key,
    })
}

/// Makes another API key for an organisation: for rotating keys.
pub async fn create_api_key(
    pool: &PgPool,
    pepper: &Pepper,
    organisation_id: &str,
    label: &str,
    mode: KeyMode,
) -> Result<IssuedKey, AdminError> {
    let organisation = Uuid::parse_str(organisation_id)
        .map(OrganisationId)
        .map_err(|_| AdminError::Invalid("an organisation id is a UUID".to_owned()))?;
    let label = label.trim();
    if label.is_empty() || label.len() > 200 {
        return Err(AdminError::Invalid("a label is 1 to 200 bytes".to_owned()));
    }
    let minted = keys::mint(mode, pepper)?;
    let mut conn = pool.acquire().await.map_err(store)?;
    let key = insert_key(&mut conn, organisation, mode, &minted.hmac, pepper, label).await?;
    Ok(IssuedKey {
        organisation_id: organisation.0.to_string(),
        api_key_id: key.0.to_string(),
        api_key: minted.key,
    })
}

/// Revokes an API key at once. `false`: no such key, or already revoked.
pub async fn revoke_api_key(pool: &PgPool, api_key_id: &str) -> Result<bool, AdminError> {
    let id = Uuid::parse_str(api_key_id)
        .map(ApiKeyId)
        .map_err(|_| AdminError::Invalid("an API key id is a UUID".to_owned()))?;
    let mut conn = pool.acquire().await.map_err(store)?;
    api_keys::revoke(&mut conn, id).await.map_err(store)
}

/// Lists `instrument` under `symbol`, what budgets call it. Safe to repeat; refused when
/// the symbol already names another instrument.
pub async fn list_instrument(
    pool: &PgPool,
    symbol: &str,
    instrument: &Instrument,
) -> Result<(), AdminError> {
    let mut conn = pool.acquire().await.map_err(store)?;
    let listed = instruments::list_canton(
        &mut conn,
        symbol,
        instrument.admin().as_str(),
        instrument.id().as_str(),
        instrument.decimals().get(),
    )
    .await;
    match listed {
        Ok(_) => {}
        Err(error) if error.refused_by(constraint::INSTRUMENT_SYMBOL) => {
            return Err(AdminError::Invalid(format!(
                "{symbol} already names another instrument"
            )));
        }
        Err(error) => return Err(store(error)),
    }
    // Listed before under another symbol: say so, or budgets in this one would be refused.
    match instruments::by_symbol(&mut conn, symbol).await {
        Ok(Some(found)) if found.ledger_id == instrument.id().as_str() => Ok(()),
        Ok(_) => Err(AdminError::Invalid(format!(
            "the instrument is already listed under a symbol other than {symbol}"
        ))),
        Err(error) => Err(store(error)),
    }
}

async fn insert_key(
    conn: &mut lg_store::PgConnection,
    organisation: OrganisationId,
    mode: KeyMode,
    hmac: &[u8; 32],
    pepper: &Pepper,
    label: &str,
) -> Result<ApiKeyId, AdminError> {
    let key = NewApiKey {
        organisation,
        mode: mode.as_str(),
        key_hmac: hmac,
        pepper_version: pepper.version(),
        label,
    };
    match api_keys::insert(conn, &key).await {
        Ok(id) => Ok(id),
        Err(StoreError::Refused {
            rule: lg_store::Rule::Unmatched,
            ..
        }) => Err(AdminError::Invalid("no such organisation".to_owned())),
        Err(error) => Err(store(error)),
    }
}

fn store<E: Into<StoreError>>(error: E) -> AdminError {
    AdminError::Store(error.into().to_string())
}
