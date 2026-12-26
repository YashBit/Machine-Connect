//! The organisation's signed actions on a rail (BUILD_README §3.2; ADR 0006, ADR 0007).
//!
//! An organisation signs only to change authority: open its account, and later grant and
//! revoke agents. Each such action has two halves. The rail *proposes* it, which gives
//! the content to be signed and its hash; the organisation signs the hash with its own
//! key, outside Liquid Gate; then the rail *carries out* the signed action. This trait is
//! what `lg-engine` sees of that, so the engine never names a chain (rule 9).
//!
//! Two kinds of action. *Opening an account* (milestone 6) signs a topology. Everything
//! else (milestone 7) is an [`Action`] by an account that exists: the ledger prepares the
//! transaction ([`Authority::propose`]), the organisation signs its hash, and the ledger
//! executes exactly what was prepared ([`Authority::execute`]).

use std::future::Future;
use std::sync::Arc;

use lg_core::OrganisationKey;

use crate::error::LedgerError;
use crate::rail::{Committed, Ledger};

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
    /// How the ledger hashed a prepared transaction; `None` for a topology.
    pub hashing_scheme: Option<String>,
    /// What signing does, in a sentence, for the person deciding.
    pub summary: String,
}

/// Something an account does on the ledger that only its organisation can sign.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Let deposits arrive without a signature each (Canton: a transfer preapproval).
    AcceptDeposits,
    /// Let an agent pay from the account with its own key, through our provider
    /// (Canton: C8's `SignedTransferDelegation`).
    RegisterAgent {
        /// The agent's name, for the summary.
        name: String,
        /// The registration every payment of this agent will be bound to.
        registration_id: String,
        /// The agent's public key (Canton: DER hex).
        agent_key: String,
    },
    /// Take that authority back on the ledger.
    RevokeAgent {
        /// The agent's name, for the summary.
        name: String,
        /// The registration to end.
        registration_id: String,
    },
}

/// The rail side of the organisation's signed actions.
pub trait Authority: Ledger + 'static {
    /// Proposes a new account for `request.key`. The rail refuses to propose one whose id
    /// isn't bound to that key (ACC-01).
    fn propose_account(
        &self,
        request: &AccountRequest,
    ) -> impl Future<Output = Result<Proposal, LedgerError>> + Send;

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

    /// Who submits the agents' payments (Canton: the provider party). Every payment an
    /// agent signs names it.
    fn provider(&self) -> &str;

    /// Prepares `action` by `account` as the command `command`, for the organisation to
    /// sign. Changes nothing on the ledger. *Not found* when there is nothing to act on:
    /// a revoke of a registration the ledger doesn't have.
    fn propose(
        &self,
        command: &str,
        account: &str,
        action: &Action,
    ) -> impl Future<Output = Result<Proposal, LedgerError>> + Send;

    /// Executes the prepared transaction in `proposal`, exactly as it was signed. Safe to
    /// repeat under the same `command`: the ledger runs a command once.
    fn execute(
        &self,
        command: &str,
        proposal: &Proposal,
        signature: &[u8; 64],
    ) -> impl Future<Output = Result<Committed, LedgerError>> + Send;

    /// Whether deposits arrive in `account` without a signature each.
    fn accepts_deposits(
        &self,
        account: &str,
    ) -> impl Future<Output = Result<bool, LedgerError>> + Send;
}

impl<A: Authority> Authority for Arc<A> {
    fn propose_account(
        &self,
        request: &AccountRequest,
    ) -> impl Future<Output = Result<Proposal, LedgerError>> + Send {
        A::propose_account(self, request)
    }

    fn open_account(
        &self,
        proposal: &Proposal,
        signature: &[u8; 64],
    ) -> impl Future<Output = Result<(), LedgerError>> + Send {
        A::open_account(self, proposal, signature)
    }

    fn account_exists(
        &self,
        ledger_ref: &str,
    ) -> impl Future<Output = Result<bool, LedgerError>> + Send {
        A::account_exists(self, ledger_ref)
    }

    fn provider(&self) -> &str {
        A::provider(self)
    }

    fn propose(
        &self,
        command: &str,
        account: &str,
        action: &Action,
    ) -> impl Future<Output = Result<Proposal, LedgerError>> + Send {
        A::propose(self, command, account, action)
    }

    fn execute(
        &self,
        command: &str,
        proposal: &Proposal,
        signature: &[u8; 64],
    ) -> impl Future<Output = Result<Committed, LedgerError>> + Send {
        A::execute(self, command, proposal, signature)
    }

    fn accepts_deposits(
        &self,
        account: &str,
    ) -> impl Future<Output = Result<bool, LedgerError>> + Send {
        A::accepts_deposits(self, account)
    }
}
