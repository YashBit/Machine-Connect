//! lg-canton: the Canton rail (BUILD_README §3.1 and §6, milestone 3).
//!
//! It talks to C8's participant over the JSON Ledger API v2 and implements `lg-rail`'s
//! `Rail` trait, so nothing above it ever sees HTTP, Canton error text or Daml.
//!
//! - [`error`]: every failed call as a [`lg_rail::LedgerError`]
//!   ([`error::from_http`], [`error::from_transport`]).
//!
//! Still to come in milestone 3: the HTTP client with its retries, the Keycloak token
//! cache, and `Rail` for Canton.

pub mod error;

pub use error::{CantonError, TransportFailure};
