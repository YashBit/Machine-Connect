//! Admission (A2, BUILD_README §3.4; ADR 0008): every signed payment is let in, or
//! refused with a reason, before anything reaches the ledger.
//!
//! On Canton the delegation caps nothing and the ledger doesn't check the instrument, so
//! admission is the only limit on what an agent can spend.
//!
//! - [`checks`]: steps 3–12 of D88 as one pure function over what admission read (D96):
//!   signed sender and provider, agent, account, receiver, budget, expiry, queue, nonce,
//!   fee, duplicate.
//!
//! Milestone 8 adds the rest card by card: `submit_payment` around the checks
//! (authenticate, lock the delegation, read, decide, hold, record), then `fee_quote` and
//! `payment_status`.

pub mod checks;
