//! lg-canton: the Canton rail (BUILD_README §3.1 and §6).
//!
//! It talks to C8's participant over the JSON Ledger API v2, so nothing above it ever
//! sees HTTP or Canton's error text. Each module has one job:
//!
//! - [`error`]: what a failed call means, as a [`lg_rail::LedgerError`].
//! - [`client`]: one call with auth and retries. Pure logic over three seams:
//!   [`Transport`], [`TokenSource`], [`Sleeper`].
//! - [`http`]: the production transport (`reqwest`) and the jittered wait.
//! - [`auth`]: the token cache and the Keycloak client-credentials grant.
//! - [`ledger`]: [`Canton`], one participant as `lg-rail` sees it: where the ledger is,
//!   an account's active contracts, what became of a command ([`lg_rail::Ledger`]).
//! - [`authority`]: the organisation's signed actions ([`lg_rail::Authority`]): its
//!   account (an external party), deposits, granting and revoking agents.
//! - [`rail`]: the money path ([`lg_rail::Rail`]): delegations, holdings, and the grouped
//!   transfer the provider submits.
//! - `registry`: Canton Coin's transfer registry, which each transfer is routed by.

pub mod auth;
pub mod authority;
pub mod client;
pub mod error;
pub mod http;
pub mod ledger;
pub mod rail;
mod registry;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod test_support;

pub use auth::{ClientCredentials, FreshToken, StaticToken, TokenCache, TokenFetcher};
pub use authority::fingerprint_from_party_id;
pub use client::{
    Body, Client, Method, Request, Response, Sleeper, TokenSource, Transport, TransportError,
};
pub use error::{CantonError, TransportFailure};
pub use http::{HttpTransport, JitterSleeper, Timeouts};
pub use ledger::{Canton, Parties};
pub use rail::canton_coin;

/// The client as production wires it: `reqwest` to the participant, tokens from
/// Keycloak's client-credentials grant (over `reqwest` too), jittered waits.
pub type ParticipantClient =
    Client<HttpTransport, TokenCache<ClientCredentials<HttpTransport>>, JitterSleeper>;
