//! Where the participant's tokens come from, chosen by configuration: a fixed token
//! (LocalNet) or Keycloak's client-credentials grant (C8's participant).

use lg_canton::{ClientCredentials, HttpTransport, StaticToken, TokenCache, TokenSource};
use lg_rail::LedgerError;

/// One of the two token sources, as one type the client can be built over.
pub enum Tokens {
    /// A fixed token.
    Static(StaticToken),
    /// Keycloak, cached.
    Keycloak(TokenCache<ClientCredentials<HttpTransport>>),
}

impl TokenSource for Tokens {
    async fn token(&self) -> Result<String, LedgerError> {
        match self {
            Tokens::Static(token) => token.token().await,
            Tokens::Keycloak(cache) => cache.token().await,
        }
    }

    async fn invalidate(&self) {
        match self {
            Tokens::Static(token) => token.invalidate().await,
            Tokens::Keycloak(cache) => cache.invalidate().await,
        }
    }
}
