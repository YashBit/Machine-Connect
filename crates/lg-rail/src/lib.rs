//! lg-rail: what every ledger looks like from above (BUILD_README §2 "Rails", §6).
//!
//! - [`error`]: [`LedgerError`], the two outcomes of a failed ledger call.
//! - [`retry`]: [`RetryPolicy`] and [`with_retries`], when a failed call may repeat.
//! - [`rail`]: the [`Ledger`] and [`Rail`] traits, and the [`Batch`], [`Delegation`] and
//!   [`Holding`] they work with.
//! - [`authority`]: the [`Authority`] trait: the organisation's signed actions.
//!
//! Every rail must also pass the conformance suite in `lg-testkit`. This crate never
//! knows a chain's transport: `lg-canton` (and later `lg-arc`) map their HTTP calls
//! and errors onto these types. It does no I/O and reads no clock.

pub mod authority;
pub mod error;
pub mod rail;
pub mod retry;

pub use authority::{AccountRequest, Action, Authority, Proposal};
pub use error::{LedgerError, RejectionKind, UnknownKind};
pub use rail::{
    Batch, BatchError, BatchId, Committed, ContractRef, Delegation, Holding, IntentRef, Ledger,
    LedgerPosition, Leg, MAX_LEGS, Outcome, Rail, RailId, SignedPayment,
};
pub use retry::{Call, CallKind, Decision, PolicyError, RetryPolicy, with_retries};
