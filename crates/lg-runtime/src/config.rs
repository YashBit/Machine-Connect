//! Settings from the environment (`dev/README.md` lists them). Read in one place; the
//! rest of the program gets typed values. A missing or malformed setting stops start-up
//! with its name, and no secret is ever printed.

use std::time::Duration;

use lg_engine::agent_api::FeeLeg;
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
    /// Onboarding's timings (`LG_SIGNING_REQUEST_TTL_SECONDS`, `LG_INSTANCE`). The worker
    /// takes its name from here too.
    pub onboarding: Settings,
    /// The participant, if this process talks to Canton (`CANTON_PARTICIPANT_URL`).
    /// The admin commands don't.
    pub canton: Option<CantonConfig>,
    /// The fee legs every Canton payment must sign now (`LG_CANTON_FEES`): the quote
    /// `GET /v1/fees` answers and admission checks (ADR 0008, D93). None by default.
    pub canton_fees: Vec<FeeLeg>,
}

/// How to reach the Canton participant.
#[derive(Clone)]
pub struct CantonConfig {
    /// The participant's JSON Ledger API (`CANTON_PARTICIPANT_URL`).
    pub participant_url: String,
    /// The synchronizer accounts are opened on (`CANTON_SYNCHRONIZER_ID`).
    pub synchronizer: String,
    /// The party that submits agents' payments and that every delegation names
    /// (`CANTON_PROVIDER_PARTY`): C8's validator party.
    pub provider: String,
    /// The DSO party, Canton Coin's administrator (`CANTON_DSO_PARTY`).
    pub dso: String,
    /// The ledger user the token belongs to (`CANTON_USER_ID`). Empty: the participant
    /// reads it from the token.
    pub user_id: String,
    /// Canton Coin's transfer registry (`CANTON_REGISTRY_URL`): the DSO's Scan.
    pub registry_url: String,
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
                    provider: required("CANTON_PROVIDER_PARTY")?,
                    dso: required("CANTON_DSO_PARTY")?,
                    user_id: get("CANTON_USER_ID").unwrap_or_default(),
                    registry_url: required("CANTON_REGISTRY_URL")?,
                    auth,
                })
            }
        };

        let canton_fees = match get("LG_CANTON_FEES") {
            Some(text) => fee_legs(&text)?,
            None => Vec::new(),
        };

        Ok(Config {
            database_url: required("DATABASE_URL")?,
            listen: get("LG_LISTEN").unwrap_or_else(|| "127.0.0.1:8080".to_owned()),
            pepper,
            onboarding,
            canton,
            canton_fees,
        })
    }
}

/// Reads `LG_CANTON_FEES`: legs joined by `,`, each `admin:id:amount`, the form a signed
/// fee renders in (`DSO::1220abcd:Amulet:0.1`). A party id holds `:` but no `,`, and an
/// instrument id holds neither (D17), so each leg splits from the right. At most one leg
/// per instrument. The amount is checked against the instrument's decimals when a payment
/// is admitted, since only the database knows them.
fn fee_legs(text: &str) -> Result<Vec<FeeLeg>, ConfigError> {
    let invalid = |why: &str| ConfigError::Invalid("LG_CANTON_FEES", why.to_owned());
    let mut legs: Vec<FeeLeg> = Vec::new();
    for leg in text.split(',').map(str::trim) {
        let mut parts = leg.rsplitn(3, ':');
        let (Some(amount), Some(id), Some(admin)) = (parts.next(), parts.next(), parts.next())
        else {
            return Err(invalid("each leg is admin:id:amount"));
        };
        let amount_ok = !amount.is_empty()
            && amount.bytes().all(|b| b.is_ascii_digit() || b == b'.')
            && amount.bytes().filter(|b| *b == b'.').count() <= 1;
        if admin.is_empty() || id.is_empty() || !amount_ok {
            return Err(invalid("each leg is admin:id:amount, the amount a decimal"));
        }
        if legs
            .iter()
            .any(|known| known.instrument_admin == admin && known.instrument_id == id)
        {
            return Err(invalid("one leg per instrument"));
        }
        legs.push(FeeLeg {
            instrument_admin: admin.to_owned(),
            instrument_id: id.to_owned(),
            amount: amount.to_owned(),
        });
    }
    Ok(legs)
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
    fn run_01_the_fee_quote_comes_from_lg_canton_fees_and_none_is_no_fee() {
        let base = [
            ("DATABASE_URL", "postgres://lg@localhost/lg"),
            ("LG_API_KEY_PEPPER", PEPPER),
        ];
        assert!(config(&base).unwrap().canton_fees.is_empty());

        let mut two = base.to_vec();
        two.push((
            "LG_CANTON_FEES",
            "DSO::1220dso:Amulet:0.1, DSO::1220dso:cETH:0.001",
        ));
        let legs = config(&two).unwrap().canton_fees;
        assert_eq!(
            legs,
            vec![
                FeeLeg {
                    instrument_admin: "DSO::1220dso".to_owned(),
                    instrument_id: "Amulet".to_owned(),
                    amount: "0.1".to_owned(),
                },
                FeeLeg {
                    instrument_admin: "DSO::1220dso".to_owned(),
                    instrument_id: "cETH".to_owned(),
                    amount: "0.001".to_owned(),
                },
            ]
        );

        for bad in [
            "Amulet:0.1",
            "DSO::1220dso:Amulet:",
            "DSO::1220dso:Amulet:1.2.3",
            "DSO::1220dso:Amulet:-1",
            "DSO::1220dso:Amulet:0.1,DSO::1220dso:Amulet:0.2",
            "DSO::1220dso:Amulet:0.1,",
        ] {
            let mut env = base.to_vec();
            env.push(("LG_CANTON_FEES", bad));
            assert!(
                matches!(config(&env), Err(ConfigError::Invalid("LG_CANTON_FEES", _))),
                "{bad}"
            );
        }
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
            ("CANTON_PROVIDER_PARTY", "c8-validator::1220"),
            ("CANTON_DSO_PARTY", "DSO::1220"),
            ("CANTON_REGISTRY_URL", "http://scan.localhost:4000"),
        ]);
        let with_canton = config(&canton).unwrap().canton.unwrap();
        assert_eq!(with_canton.synchronizer, "global-domain::1220");
        assert_eq!(with_canton.provider, "c8-validator::1220");
        assert_eq!(with_canton.user_id, "");
        for name in [
            "CANTON_PROVIDER_PARTY",
            "CANTON_DSO_PARTY",
            "CANTON_REGISTRY_URL",
        ] {
            let without: Vec<_> = canton.iter().copied().filter(|(n, _)| *n != name).collect();
            assert_eq!(config(&without).err(), Some(ConfigError::Missing(name)));
        }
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
