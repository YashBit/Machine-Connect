//! Use cases: onboard, register, admit, drain, reconcile, confirm. Decides *what*
//! happens; `lg-api` and `lg-worker` only carry requests in and answers out (P4).
//!
//! - [`agent_api`]: what an agent can ask: a fee quote, a payment, a payment's status
//!   (milestone 5 fixes the questions; admission answers them in milestone 8).

pub mod agent_api;
