//! lg-testkit: test tools shared by every crate (P3). A dev-dependency only, never
//! part of a production build (checked by `tools/archcheck`).
//!
//! - [`agent_key`]: [`TestAgentKey`], an agent's signing key for tests, built on `k256`
//!   so this crate never needs `lg-core`'s `signer` feature.
//! - [`fake_rail`]: [`FakeRail`], an in-memory Canton-like ledger with scripted faults.
//! - [`conformance`]: the suite every `Rail` must pass, and the [`conformance::Harness`]
//!   a test environment implements to run it.
//! - [`fake_authority`]: [`FakeAuthority`], the organisation's signed actions on a
//!   scripted ledger.
//! - [`org_key`]: [`TestOrgKey`], an organisation's Ed25519 key for tests.
//! - [`db`]: builders for the L1 tests: one call makes a complete, valid set of rows
//!   (the key scenario's research firm), so a test writes only the rows it is about.
//!
//! Coming later: crash-point injection (milestones 7 and 8).

// Test tools: a broken fixture should stop the test loudly, not return an error.
#![allow(clippy::expect_used)]

pub mod agent_key;
pub mod conformance;
pub mod db;
pub mod fake_authority;
pub mod fake_rail;
pub mod org_key;

pub use agent_key::TestAgentKey;
pub use fake_authority::{FakeAuthority, Opening};
pub use fake_rail::{FakeRail, SubmitFault};
pub use org_key::TestOrgKey;
