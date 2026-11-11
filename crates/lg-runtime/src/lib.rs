//! lg-runtime: the wiring both apps share (P4). It reads the settings, opens the
//! database (applying migrations, D80), builds the Canton rail and the engine over them,
//! and runs the operators' commands. The only crate that names `lg-canton` (later
//! `lg-arc`). It holds no business rule.
//!
//! - [`config`]: [`Config`], from the environment.
//! - [`engines`]: what the API serves, over one database: the organisation's use cases
//!   (over Canton) and the agent's (admission, milestone 8).
//! - [`admin`]: the operators' commands (D74).

pub mod config;
mod tokens;

use lg_canton::{CantonAuthority, Client, ClientCredentials, HttpTransport, JitterSleeper};
use lg_canton::{StaticToken, Timeouts, TokenCache};
use lg_engine::admin::AdminError;
use lg_engine::admission::Admission;
use lg_engine::onboarding::Onboarding;
use lg_store::PgPool;
use thiserror::Error;

pub use config::{CantonAuth, CantonConfig, Config, ConfigError};
pub use lg_engine::admin::IssuedKey;
pub use lg_engine::keys::KeyMode;
pub use tokens::Tokens;

/// The Canton rail as production wires it.
pub type CantonRail = CantonAuthority<HttpTransport, Tokens, JitterSleeper>;

/// The organisation's use cases as production wires them.
pub type OrganisationEngine = Onboarding<CantonRail>;

/// The agent's use cases as production wires them: admission over the database, with
/// the fee quote from the settings.
pub type AgentEngine = Admission;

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
    let client = Client::new(transport, tokens, JitterSleeper);
    Ok(CantonAuthority::new(client, config.synchronizer.clone()))
}

/// What the API serves, over one database: the organisation's use cases over Canton,
/// and the agent's, admission.
pub async fn engines(config: &Config) -> Result<(OrganisationEngine, AgentEngine), RuntimeError> {
    let canton_config = config
        .canton
        .as_ref()
        .ok_or(ConfigError::Missing("CANTON_PARTICIPANT_URL"))?;
    let rail = canton(canton_config)?;
    let pool = database(config).await?;
    let agent = Admission::new(pool.clone(), config.canton_fees.clone());
    let organisation =
        Onboarding::new(pool, rail, config.pepper.clone(), config.onboarding.clone());
    Ok((organisation, agent))
}

/// The operators' commands (D74), each on its own connection to the database.
pub mod admin {
    use crate::{Config, IssuedKey, KeyMode, RuntimeError, database};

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
