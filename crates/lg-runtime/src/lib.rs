//! lg-runtime: the wiring both apps share (P4). It reads the settings, opens the
//! database (applying migrations, D80), builds the Canton rail and the engine over them,
//! and runs the operators' commands. The only crate that names `lg-canton` (later
//! `lg-arc`). It holds no business rule.
//!
//! - [`config`]: [`Config`], from the environment.
//! - [`engines`]: what the API serves, over one database: the organisation's use cases and
//!   the agent's (admission, milestone 8), both over Canton.
//! - [`chores`]: what the worker runs, over the same: sending payments, settling them, and
//!   finishing the organisation's signed actions (milestone 9).
//! - [`admin`]: the operators' commands (D74).

pub mod config;
mod tokens;

use std::sync::Arc;

use lg_canton::{Canton, Client, ClientCredentials, HttpTransport, JitterSleeper, Parties};
use lg_canton::{StaticToken, Timeouts, TokenCache};
use lg_engine::admin::AdminError;
use lg_engine::admission::Admission;
use lg_engine::grants::SettleSigned;
use lg_engine::onboarding::Onboarding;
use lg_engine::payments::{self, Payments, SendDue, SettleDue};
use lg_store::PgPool;
use thiserror::Error;

pub use config::{CantonAuth, CantonConfig, Config, ConfigError};
pub use lg_engine::admin::IssuedKey;
pub use lg_engine::keys::KeyMode;
pub use tokens::Tokens;

/// The Canton rail as production wires it.
pub type CantonRail = Canton<HttpTransport, Tokens, JitterSleeper>;

/// One Canton rail, shared by every engine of a process: one client, one token cache.
pub type SharedRail = Arc<CantonRail>;

/// The organisation's use cases as production wires them.
pub type OrganisationEngine = Onboarding<SharedRail>;

/// The agent's use cases as production wires them: admission over the database and the
/// organisation's holdings, with the fee quote from the settings.
pub type AgentEngine = Admission<SharedRail>;

/// What the worker runs.
pub struct Chores {
    /// Sends payments that wait.
    pub send: SendDue<SharedRail>,
    /// Settles payments whose outcome isn't recorded.
    pub settle: SettleDue<SharedRail>,
    /// Finishes the organisation's signed actions whose outcome isn't recorded.
    pub signed: SettleSigned<SharedRail>,
}

/// Why the program can't start or a command can't run.
#[derive(Debug, Error)]
pub enum RuntimeError {
    /// The settings.
    #[error("configuration: {0}")]
    Config(#[from] ConfigError),
    /// The database can't be reached or migrated.
    #[error("database: {0}")]
    Database(String),
    /// The participant can't be set up.
    #[error("canton: {0}")]
    Canton(String),
    /// An operator's command did nothing.
    #[error(transparent)]
    Admin(#[from] AdminError),
}

/// The database, with every migration applied (D80).
pub async fn database(config: &Config) -> Result<PgPool, RuntimeError> {
    let pool = PgPool::connect(&config.database_url)
        .await
        .map_err(|e| RuntimeError::Database(e.to_string()))?;
    lg_store::MIGRATOR
        .run(&pool)
        .await
        .map_err(|e| RuntimeError::Database(e.to_string()))?;
    Ok(pool)
}

/// The Canton rail over the participant `config` names.
pub fn canton(config: &CantonConfig) -> Result<CantonRail, RuntimeError> {
    let transport = HttpTransport::new(config.participant_url.clone(), Timeouts::DEFAULT)
        .map_err(|e| RuntimeError::Canton(e.detail))?;
    let tokens = match &config.auth {
        CantonAuth::Static(token) => Tokens::Static(StaticToken::new(token.clone())),
        CantonAuth::ClientCredentials {
            server_url,
            token_path,
            client_id,
            client_secret,
            audience,
        } => {
            let server = HttpTransport::new(server_url.clone(), Timeouts::DEFAULT)
                .map_err(|e| RuntimeError::Canton(e.detail))?;
            let mut grant = ClientCredentials::new(
                server,
                token_path.clone(),
                client_id.clone(),
                client_secret.clone(),
            );
            if let Some(audience) = audience {
                grant = grant.with_field("audience", audience.clone());
            }
            Tokens::Keycloak(TokenCache::new(grant))
        }
    };
    let registry = HttpTransport::new(config.registry_url.clone(), Timeouts::DEFAULT)
        .map_err(|e| RuntimeError::Canton(e.detail))?;
    let client = Client::new(transport, tokens, JitterSleeper);
    Ok(Canton::new(client, config.synchronizer.clone())
        .with_parties(Parties {
            provider: config.provider.clone(),
            dso: config.dso.clone(),
            user_id: config.user_id.clone(),
        })
        .with_registry(registry))
}

/// The rail and the database: what every serving process starts from.
async fn ground(config: &Config) -> Result<(SharedRail, PgPool), RuntimeError> {
    let canton_config = config
        .canton
        .as_ref()
        .ok_or(ConfigError::Missing("CANTON_PARTICIPANT_URL"))?;
    let rail = Arc::new(canton(canton_config)?);
    Ok((rail, database(config).await?))
}

/// What the API serves, over one database: the organisation's use cases and the agent's
/// (admission), both over Canton.
pub async fn engines(config: &Config) -> Result<(OrganisationEngine, AgentEngine), RuntimeError> {
    let (rail, pool) = ground(config).await?;
    let agent = Admission::new(pool.clone(), rail.clone(), config.canton_fees.clone());
    let organisation =
        Onboarding::new(pool, rail, config.pepper.clone(), config.onboarding.clone());
    Ok((organisation, agent))
}

/// What the worker runs, over one database.
pub async fn chores(config: &Config) -> Result<Chores, RuntimeError> {
    let (rail, pool) = ground(config).await?;
    let settings = payments::Settings {
        instance: config.onboarding.instance.clone(),
        ..payments::Settings::default()
    };
    let payments = Arc::new(Payments::new(pool.clone(), rail.clone(), settings));
    Ok(Chores {
        send: SendDue(payments.clone()),
        settle: SettleDue(payments),
        signed: SettleSigned(Onboarding::new(
            pool,
            rail,
            config.pepper.clone(),
            config.onboarding.clone(),
        )),
    })
}

/// The operators' commands (D74), each on its own connection to the database.
pub mod admin {
    use lg_canton::canton_coin;

    use crate::{Config, IssuedKey, KeyMode, RuntimeError, database, ground};

    /// Makes the ledger and the database ready for payments: C8's `TransferWithFee`
    /// contract, created if the provider has none, and Canton Coin among the instruments
    /// (`CC`). Safe to repeat. Answers with the contract's id.
    pub async fn setup_canton(config: &Config) -> Result<String, RuntimeError> {
        let (rail, pool) = ground(config).await?;
        let dso = config.canton.as_ref().map_or("", |canton| &canton.dso);
        let coin = canton_coin(dso)
            .ok_or_else(|| RuntimeError::Canton(format!("{dso} is not a party id")))?;
        lg_engine::admin::list_instrument(&pool, "CC", &coin).await?;
        rail.ensure_transfer_contract()
            .await
            .map_err(|error| RuntimeError::Canton(error.detail().to_owned()))
    }

    /// Makes an organisation, its first owner and its first API key.
    pub async fn create_organisation(
        config: &Config,
        name: &str,
        owner_email: &str,
        mode: KeyMode,
    ) -> Result<IssuedKey, RuntimeError> {
        let pool = database(config).await?;
        let issued =
            lg_engine::admin::create_organisation(&pool, &config.pepper, name, owner_email, mode)
                .await?;
        Ok(issued)
    }

    /// Makes another API key for an organisation.
    pub async fn create_api_key(
        config: &Config,
        organisation_id: &str,
        label: &str,
        mode: KeyMode,
    ) -> Result<IssuedKey, RuntimeError> {
        let pool = database(config).await?;
        let issued =
            lg_engine::admin::create_api_key(&pool, &config.pepper, organisation_id, label, mode)
                .await?;
        Ok(issued)
    }

    /// Revokes an API key. `false`: no such live key.
    pub async fn revoke_api_key(config: &Config, api_key_id: &str) -> Result<bool, RuntimeError> {
        let pool = database(config).await?;
        Ok(lg_engine::admin::revoke_api_key(&pool, api_key_id).await?)
    }
}
