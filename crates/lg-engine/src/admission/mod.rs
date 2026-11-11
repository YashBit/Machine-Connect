//! Admission (A2, BUILD_README §3.4; ADR 0008): every signed payment is let in, or
//! refused with a reason, before anything reaches the ledger.
//!
//! On Canton the delegation caps nothing and the ledger doesn't check the instrument, so
//! admission is the only limit on what an agent can spend.
//!
//! - [`admit`]: [`Admission`] and `submit_payment`, one transaction per payment:
//!   authenticate (writing nothing until the signature checks out), lock the agent's
//!   delegation, catch a repeat, run the checks, hold the budgets, record the decision.
//! - [`checks`]: steps 3–12 of D88 as one pure function over what admission read (D96):
//!   signed sender and provider, agent, account, receiver, budget, expiry, queue, nonce,
//!   fee, duplicate.
//!
//! `fee_quote` and `payment_status` follow in card D, which also makes [`Admission`] the
//! engine behind the agent's HTTP routes (`AgentApi`).

pub mod admit;
pub mod checks;

pub use admit::Admission;
