//! Use cases: onboard, register, admit, drain, reconcile, confirm. Decides *what*
//! happens; `lg-api` and `lg-worker` only carry requests in and answers out (P4).
//!
//! - [`agent_api`]: what an agent can ask: a fee quote, a payment, a payment's status
//!   (milestone 5 fixes the questions; admission answers them in milestone 8).
//! - [`admission`]: admission (A2, ADR 0008): the checks every payment passes or is
//!   refused by (milestone 8).
//! - [`organisation_api`]: what the organisation can ask: open its account, see a
//!   signing request, sign it (milestone 6).
//! - [`onboarding`]: [`onboarding::Onboarding`], those use cases over the database and
//!   a rail's [`lg_rail::Authority`].
//! - [`keys`]: API keys: made from the OS's randomness, stored only as an HMAC.
//! - [`admin`]: the operators' commands: an organisation and its keys (v0.1).
//!
//! It never names a chain (rule 9) and never holds a database transaction open across
//! a ledger call (rule 2).

pub mod admin;
pub mod admission;
pub mod agent_api;
pub mod keys;
pub mod onboarding;
pub mod organisation_api;
