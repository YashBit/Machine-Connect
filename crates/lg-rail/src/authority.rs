//! The organisation's signed actions on a rail (BUILD_README §3.2; ADR 0006, ADR 0007).
//!
//! An organisation signs only to change authority: open its account, and later grant and
//! revoke agents. Each such action has two halves. The rail *proposes* it, which gives
//! the content to be signed and its hash; the organisation signs the hash with its own
//! key, outside Liquid Gate; then the rail *carries out* the signed action. This trait is
//! what `lg-engine` sees of that, so the engine never names a chain (rule 9).
//!
//! Milestone 6 has one action: opening an account. Interactive submissions (deposits,
//! delegations) join in milestone 7.

use std::future::Future;

use lg_core::OrganisationKey;

use crate::error::LedgerError;
use crate::rail::LedgerPosition;

/// What opening an account needs: the organisation's key, and a hint for its id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountRequest {
    /// An opaque, random label the rail may build the account's id from.
    pub hint: String,
    /// The organisation's key, the only key that will control the account.
    pub key: OrganisationKey,
}

/// A proposed action, as the organisation must see it to sign it (D68).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    /// The account the action is for (Canton: the party id).
    pub ledger_ref: String,
    /// What the organisation signs: the rail's hash of `content`.
    pub hash: Vec<u8>,
    /// Everything the hash covers, as the rail gave it (Canton: base64 topology
    /// transactions). Kept as is and handed back to carry the action out.
    pub content: Vec<String>,
    /// What signing does, in a sentence, for the person deciding.
    pub summary: String,
}

/// The rail side of the organisation's signed actions.
pub trait Authority: Send + Sync + 'static {
    /// Proposes a new account for `request.key`. The rail refuses to propose one whose id
    /// isn't bound to that key (ACC-01).
    fn propose_account(
        &self,
        request: &AccountRequest,
    ) -> impl Future<Output = Result<Proposal, LedgerError>> + Send;

    /// Where the ledger is now. Recorded before an action is carried out, so a later
    /// check knows where to start reading (the write-ahead).
    fn position(&self) -> impl Future<Output = Result<LedgerPosition, LedgerError>> + Send;

    /// Opens the account `proposal` describes, with the organisation's signature over its
    /// hash. Safe to repeat: an account that already exists is a success.
    fn open_account(
        &self,
        proposal: &Proposal,
        signature: &[u8; 64],
    ) -> impl Future<Output = Result<(), LedgerError>> + Send;

    /// Whether the account `ledger_ref` exists on the ledger.
    fn account_exists(
        &self,
        ledger_ref: &str,
    ) -> impl Future<Output = Result<bool, LedgerError>> + Send;
}
