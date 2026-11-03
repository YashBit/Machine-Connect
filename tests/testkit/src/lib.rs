//! lg-testkit: test tools shared by every crate (P3). A dev-dependency only, never
//! part of a production build (checked by `tools/archcheck`).
//!
//! - [`agent_key`]: [`TestAgentKey`], an agent's signing key for tests, built on `k256`
//!   so this crate never needs `lg-core`'s `signer` feature.
//! - [`fake_rail`]: [`FakeRail`], an in-memory Canton-like ledger with scripted faults.
//! - [`conformance`]: the suite every `Rail` must pass, and the [`conformance::Harness`]
//!   a test environment implements to run it.
//!
//! Coming later: the Postgres harness (milestone 3), builders and crash-point
//! injection (milestones 6 and 7).

// Test tools: a broken fixture should stop the test loudly, not return an error.
#![allow(clippy::expect_used)]

pub mod agent_key;
pub mod conformance;
pub mod fake_rail;

pub use agent_key::TestAgentKey;
pub use fake_rail::{FakeRail, SubmitFault};
