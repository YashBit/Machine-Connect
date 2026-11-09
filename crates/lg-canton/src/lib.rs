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
//! - [`authority`]: opening an organisation's account (an external party), as
//!   `lg-rail`'s [`lg_rail::Authority`].
//!
//! Milestone 3 builds these. `Rail` for Canton arrives with the milestones that use
//! it: reading delegations with registration (6), the grouped transfer with the
//! drain (8).

pub mod auth;
pub mod authority;
pub mod client;
pub mod error;
pub mod http;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod test_support;

pub use auth::{ClientCredentials, FreshToken, StaticToken, TokenCache, TokenFetcher};
pub use authority::{CantonAuthority, fingerprint_from_party_id};
pub use client::{
    Body, Client, Method, Request, Response, Sleeper, TokenSource, Transport, TransportError,
};
pub use error::{CantonError, TransportFailure};
pub use http::{HttpTransport, JitterSleeper, Timeouts};

/// The client as production wires it: `reqwest` to the participant, tokens from
/// Keycloak's client-credentials grant (over `reqwest` too), jittered waits.
pub type ParticipantClient =
    Client<HttpTransport, TokenCache<ClientCredentials<HttpTransport>>, JitterSleeper>;
