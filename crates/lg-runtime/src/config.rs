//! Settings from the environment (`dev/README.md` lists them). Read in one place; the
//! rest of the program gets typed values. A missing or malformed setting stops start-up
//! with its name, and no secret is ever printed.

use std::time::Duration;

use lg_engine::keys::Pepper;
use lg_engine::onboarding::Settings;
use thiserror::Error;

/// Why the settings can't be used.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ConfigError {
    /// A required setting is missing.
    #[error("{0} is not set")]
    Missing(&'static str),
    /// A setting can't be read. Says which and why, never its value.
    #[error("{0}: {1}")]
    Invalid(&'static str, String),
}

/// Everything the apps need. Not `Debug`: it holds secrets.
#[derive(Clone)]
pub struct Config {
    /// Postgres (`DATABASE_URL`).
    pub database_url: String,
    /// Where the API listens (`LG_LISTEN`, default `127.0.0.1:8080`).
    pub listen: String,
    /// The pepper API keys are hashed under (`LG_API_KEY_PEPPER`, hex, at least 32
    /// bytes; `LG_API_KEY_PEPPER_VERSION`, default 1).
    pub pepper: Pepper,
    /// Onboarding's timings (`LG_SIGNING_REQUEST_TTL_SECONDS`, `LG_INSTANCE`).
    pub onboarding: Settings,
    /// The participant, if this process talks to Canton (`CANTON_PARTICIPANT_URL`).
    /// The admin commands don't.
    pub canton: Option<CantonConfig>,
}

/// How to reach the Canton participant.
#[derive(Clone)]
pub struct CantonConfig {
    /// The participant's JSON Ledger API (`CANTON_PARTICIPANT_URL`).
    pub participant_url: String,
    /// The synchronizer accounts are opened on (`CANTON_SYNCHRONIZER_ID`).
    pub synchronizer: String,
    /// Where tokens come from.
    pub auth: CantonAuth,
}

/// Where the participant's access tokens come from.
#[derive(Clone)]
pub enum CantonAuth {
    /// A fixed token (`CANTON_TOKEN`), as LocalNet's development auth uses.
    Static(String),
    /// Keycloak's client-credentials grant, as C8's participant uses.
    ClientCredentials {
        /// The identity provider (`CANTON_TOKEN_SERVER_URL`).
        server_url: String,
        /// Its token endpoint (`CANTON_TOKEN_PATH`).
        token_path: String,
        /// `CANTON_CLIENT_ID`.
        client_id: String,
        /// `CANTON_CLIENT_SECRET`.
        client_secret: String,
        /// `CANTON_AUDIENCE`, if the provider wants one.
        audience: Option<String>,
    },
}

impl Config {
    /// The settings from this process's environment.
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// The settings from `get`, which answers a setting's value by name.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let get = |name: &str| get(name).filter(|value| !value.trim().is_empty());
        let required = |name: &'static str| get(name).ok_or(ConfigError::Missing(name));

        let secret = hex::decode(required("LG_API_KEY_PEPPER")?.trim())
            .map_err(|_| ConfigError::Invalid("LG_API_KEY_PEPPER", "must be hex".to_owned()))?;
        let version = match get("LG_API_KEY_PEPPER_VERSION") {
            Some(text) => text.trim().parse::<i16>().map_err(|_| {
                ConfigError::Invalid("LG_API_KEY_PEPPER_VERSION", "must be a number".to_owned())
            })?,
            None => 1,
        };
        let pepper = Pepper::new(version, secret)
            .map_err(|e| ConfigError::Invalid("LG_API_KEY_PEPPER", e.to_string()))?;

        let mut onboarding = Settings::default();
        if let Some(instance) = get("LG_INSTANCE") {
            onboarding.instance = instance;
        }
        if let Some(text) = get("LG_SIGNING_REQUEST_TTL_SECONDS") {
            let seconds = text.trim().parse::<u64>().map_err(|_| {
                ConfigError::Invalid(
                    "LG_SIGNING_REQUEST_TTL_SECONDS",
                    "must be a number".to_owned(),
                )
            })?;
            onboarding.request_ttl = Duration::from_secs(seconds);
        }

        let canton = match get("CANTON_PARTICIPANT_URL") {
            None => None,
            Some(participant_url) => {
                let auth = match get("CANTON_TOKEN") {
                    Some(token) => CantonAuth::Static(token),
                    None => CantonAuth::ClientCredentials {
                        server_url: required("CANTON_TOKEN_SERVER_URL")?,
                        token_path: required("CANTON_TOKEN_PATH")?,
                        client_id: required("CANTON_CLIENT_ID")?,
                        client_secret: required("CANTON_CLIENT_SECRET")?,
                        audience: get("CANTON_AUDIENCE"),
                    },
                };
                Some(CantonConfig {
                    participant_url,
                    synchronizer: required("CANTON_SYNCHRONIZER_ID")?,
                    auth,
                })
            }
        };

        Ok(Config {
            database_url: required("DATABASE_URL")?,
            listen: get("LG_LISTEN").unwrap_or_else(|| "127.0.0.1:8080".to_owned()),
            pepper,
            onboarding,
            canton,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const PEPPER: &str = "5ec2e75ec2e75ec2e75ec2e75ec2e75ec2e75ec2e75ec2e75ec2e75ec2e75ec2";

    fn config(pairs: &[(&str, &str)]) -> Result<Config, ConfigError> {
        let env: HashMap<String, String> = pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        Config::from_lookup(|name| env.get(name).cloned())
    }

    #[test]
    fn run_01_settings_come_from_the_environment_and_a_bad_one_stops_start_up_by_name() {
        let base = [
            ("DATABASE_URL", "postgres://lg@localhost/lg"),
            ("LG_API_KEY_PEPPER", PEPPER),
        ];
        let minimal = config(&base).unwrap();
        assert_eq!(minimal.listen, "127.0.0.1:8080");
        assert_eq!(minimal.pepper.version(), 1);
        assert!(
            minimal.canton.is_none(),
            "the admin commands need no ledger"
        );

        let mut canton = base.to_vec();
        canton.extend([
            ("CANTON_PARTICIPANT_URL", "http://localhost:7575"),
            ("CANTON_SYNCHRONIZER_ID", "global-domain::1220"),
            ("CANTON_TOKEN", "dev-token"),
        ]);
        let with_canton = config(&canton).unwrap().canton.unwrap();
        assert_eq!(with_canton.synchronizer, "global-domain::1220");
        assert!(matches!(with_canton.auth, CantonAuth::Static(_)));

        assert_eq!(
            config(&base[..1]).err(),
            Some(ConfigError::Missing("LG_API_KEY_PEPPER"))
        );
        let mut no_sync = base.to_vec();
        no_sync.extend([
            ("CANTON_PARTICIPANT_URL", "http://x"),
            ("CANTON_TOKEN", "t"),
        ]);
        assert_eq!(
            config(&no_sync).err(),
            Some(ConfigError::Missing("CANTON_SYNCHRONIZER_ID"))
        );

        for bad in ["not-hex", "abcd"] {
            let error = config(&[("DATABASE_URL", "postgres://x"), ("LG_API_KEY_PEPPER", bad)])
                .err()
                .unwrap();
            assert!(
                matches!(error, ConfigError::Invalid("LG_API_KEY_PEPPER", _)),
                "{bad}"
            );
            assert!(!error.to_string().contains(bad), "a secret never prints");
        }
    }
}
