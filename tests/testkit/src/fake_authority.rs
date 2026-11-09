//! [`FakeAuthority`]: the organisation's signed actions on a scripted ledger (L2). It
//! proposes accounts bound to the key it is given, and opens them, refuses them, or loses
//! the answer, as the test says.

use std::collections::BTreeSet;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};

use lg_rail::{
    AccountRequest, Authority, LedgerError, LedgerPosition, Proposal, RejectionKind, UnknownKind,
};

/// What [`Authority::open_account`] does next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opening {
    /// The party is allocated and the answer arrives.
    Allocates,
    /// The ledger refuses: nothing happened.
    Refuses(String),
    /// The party is allocated, but the answer is lost on the way back.
    LosesTheAnswer,
    /// No answer, and nothing happened yet.
    Stalls,
}

#[derive(Debug)]
struct State {
    opening: Opening,
    parties: BTreeSet<String>,
    openings: Vec<(String, [u8; 64])>,
    position: u64,
}

/// A scripted ledger for opening accounts. Clones share one ledger.
#[derive(Debug, Clone)]
pub struct FakeAuthority(Arc<Mutex<State>>);

impl Default for FakeAuthority {
    fn default() -> Self {
        FakeAuthority(Arc::new(Mutex::new(State {
            opening: Opening::Allocates,
            parties: BTreeSet::new(),
            openings: Vec::new(),
            position: 100,
        })))
    }
}

impl FakeAuthority {
    /// A ledger that allocates every signed account.
    pub fn new() -> Self {
        Self::default()
    }

    /// What the next openings do.
    pub fn will(&self, opening: Opening) {
        self.state().opening = opening;
    }

    /// Makes a party visible, as an allocation finishing late would.
    pub fn add_party(&self, party: &str) {
        self.state().parties.insert(party.to_owned());
    }

    /// Whether the party exists.
    pub fn has_party(&self, party: &str) -> bool {
        self.state().parties.contains(party)
    }

    /// Every opening asked for: the party and the signature sent.
    pub fn openings(&self) -> Vec<(String, [u8; 64])> {
        self.state().openings.clone()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // A test that panicked while holding the lock has already failed.
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl Authority for FakeAuthority {
    fn propose_account(
        &self,
        request: &AccountRequest,
    ) -> impl Future<Output = Result<Proposal, LedgerError>> + Send {
        let key = request.key.as_bytes();
        // Bound to the key as Canton binds it: the party id ends with a fingerprint of it.
        let fingerprint = format!("1220{}", hex::encode(&key[..8]));
        let mut hash = vec![0x12, 0x20];
        hash.extend_from_slice(key);
        let proposal = Proposal {
            ledger_ref: format!("{}::{fingerprint}", request.hint),
            hash,
            content: vec!["dG9wb2xvZ3kx".to_owned(), "dG9wb2xvZ3ky".to_owned()],
            summary: "Create the party, controlled only by your key.".to_owned(),
        };
        async move { Ok(proposal) }
    }

    fn position(&self) -> impl Future<Output = Result<LedgerPosition, LedgerError>> + Send {
        let position = {
            let mut state = self.state();
            state.position += 1;
            state.position
        };
        async move { Ok(LedgerPosition(position)) }
    }

    fn open_account(
        &self,
        proposal: &Proposal,
        signature: &[u8; 64],
    ) -> impl Future<Output = Result<(), LedgerError>> + Send {
        let outcome = {
            let mut state = self.state();
            state
                .openings
                .push((proposal.ledger_ref.clone(), *signature));
            match state.opening.clone() {
                Opening::Allocates => {
                    state.parties.insert(proposal.ledger_ref.clone());
                    Ok(())
                }
                Opening::Refuses(why) => {
                    Err(LedgerError::rejected(RejectionKind::InvalidRequest, why))
                }
                Opening::LosesTheAnswer => {
                    state.parties.insert(proposal.ledger_ref.clone());
                    Err(LedgerError::unknown(
                        UnknownKind::ConnectionLost,
                        "answer lost",
                    ))
                }
                Opening::Stalls => Err(LedgerError::unknown(UnknownKind::Timeout, "no answer")),
            }
        };
        async move { outcome }
    }

    fn account_exists(
        &self,
        ledger_ref: &str,
    ) -> impl Future<Output = Result<bool, LedgerError>> + Send {
        let exists = self.state().parties.contains(ledger_ref);
        async move { Ok(exists) }
    }
}
