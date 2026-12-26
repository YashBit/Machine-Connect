//! [`FakeAuthority`]: the organisation's signed actions on a scripted ledger (L2). It
//! proposes accounts bound to the key it is given, and prepared transactions bound to
//! their command; it carries out what is signed, refuses it, or loses the answer, as the
//! test says. Over a [`FakeRail`] ([`FakeAuthority::over`]), a registered agent can then
//! pay, and a revoked one can't.

use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};

use lg_core::canton_v3::AgentPublicKey;
use lg_rail::{
    AccountRequest, Action, Authority, Committed, Ledger, LedgerError, LedgerPosition, Outcome,
    Proposal, Rail, RejectionKind, UnknownKind,
};

use crate::fake_rail::FakeRail;

/// What the next signed action does: [`Authority::open_account`] or
/// [`Authority::execute`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opening {
    /// It happens (the party is allocated) and the answer arrives.
    Allocates,
    /// The ledger refuses: nothing happened.
    Refuses(String),
    /// It happens, but the answer is lost on the way back.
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
    /// Every prepared command: by whom, and what it does.
    prepared: HashMap<String, (String, Action)>,
    /// What each executed or refused command came to.
    outcomes: HashMap<String, Outcome>,
    /// Commands sent, in order, with repeats.
    executions: Vec<String>,
    /// Parties whose deposits arrive on their own.
    accepting: BTreeSet<String>,
    /// Why the next proposal fails, if it does.
    next_proposal: Option<LedgerError>,
}

/// A scripted ledger for opening accounts. Clones share one ledger.
#[derive(Debug, Clone)]
pub struct FakeAuthority {
    state: Arc<Mutex<State>>,
    rail: Arc<FakeRail>,
}

impl Default for FakeAuthority {
    fn default() -> Self {
        Self::over(Arc::new(FakeRail::new("c8-validator::1220c8")))
    }
}

impl FakeAuthority {
    /// A ledger that allocates every signed account.
    pub fn new() -> Self {
        Self::default()
    }

    /// A ledger whose delegations live on `rail`, and whose provider is the rail's.
    pub fn over(rail: Arc<FakeRail>) -> Self {
        FakeAuthority {
            state: Arc::new(Mutex::new(State {
                opening: Opening::Allocates,
                parties: BTreeSet::new(),
                openings: Vec::new(),
                position: 100,
                prepared: HashMap::new(),
                outcomes: HashMap::new(),
                executions: Vec::new(),
                accepting: BTreeSet::new(),
                next_proposal: None,
            })),
            rail,
        }
    }

    /// The next proposal fails like this.
    pub fn fail_next_proposal(&self, error: LedgerError) {
        self.state().next_proposal = Some(error);
    }

    /// Every command executed, in order, with repeats.
    pub fn executions(&self) -> Vec<String> {
        self.state().executions.clone()
    }

    /// The provider accepts the party's deposits proposal.
    pub fn accept_deposits_of(&self, party: &str) {
        self.state().accepting.insert(party.to_owned());
    }

    /// What the next signed actions do.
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
        self.state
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
            hashing_scheme: None,
            summary: "Create the party, controlled only by your key.".to_owned(),
        };
        async move { Ok(proposal) }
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

    fn provider(&self) -> &str {
        self.rail.provider()
    }

    async fn propose(
        &self,
        command: &str,
        account: &str,
        action: &Action,
    ) -> Result<Proposal, LedgerError> {
        if let Some(error) = self.state().next_proposal.take() {
            return Err(error);
        }
        if let Action::RevokeAgent {
            registration_id, ..
        } = action
            && self
                .rail
                .delegation(account, registration_id)
                .await?
                .is_none()
        {
            return Err(LedgerError::rejected(
                RejectionKind::NotFound,
                "no such delegation",
            ));
        }
        self.state()
            .prepared
            .insert(command.to_owned(), (account.to_owned(), action.clone()));
        // Bound to the command, as Canton's hash is: its id, padded to 32 bytes.
        let mut hash: Vec<u8> = command.bytes().filter(|b| *b != b'-').collect();
        hash.resize(32, 0);
        Ok(Proposal {
            ledger_ref: account.to_owned(),
            hash,
            content: vec!["cHJlcGFyZWQ=".to_owned()],
            hashing_scheme: Some("HASHING_SCHEME_VERSION_V2".to_owned()),
            summary: format!("{action:?}").chars().take(400).collect(),
        })
    }

    async fn execute(
        &self,
        command: &str,
        _proposal: &Proposal,
        _signature: &[u8; 64],
    ) -> Result<Committed, LedgerError> {
        let mut state = self.state();
        state.executions.push(command.to_owned());
        if matches!(state.outcomes.get(command), Some(Outcome::Committed(_))) {
            return Err(LedgerError::unknown(
                UnknownKind::Duplicate,
                "DUPLICATE_COMMAND",
            ));
        }
        let opening = state.opening.clone();
        if let Opening::Refuses(why) = &opening {
            let error = LedgerError::rejected(RejectionKind::LedgerRule, why.clone());
            state
                .outcomes
                .insert(command.to_owned(), Outcome::Rejected(error.clone()));
            return Err(error);
        }
        if opening == Opening::Stalls {
            return Err(LedgerError::unknown(UnknownKind::Timeout, "no answer"));
        }
        let (account, action) = state
            .prepared
            .get(command)
            .cloned()
            .expect("only a prepared command is executed");
        match action {
            Action::AcceptDeposits => {}
            Action::RegisterAgent {
                registration_id,
                agent_key,
                ..
            } => {
                let key = AgentPublicKey::from_der_hex(&agent_key).expect("a checked agent key");
                self.rail.register(&account, &registration_id, &key);
            }
            Action::RevokeAgent {
                registration_id, ..
            } => self.rail.revoke(&registration_id),
        }
        state.position += 1;
        let committed = Committed {
            update_id: format!("fake-action-{}", state.position),
            position: Some(LedgerPosition(state.position)),
        };
        state
            .outcomes
            .insert(command.to_owned(), Outcome::Committed(committed.clone()));
        if opening == Opening::LosesTheAnswer {
            return Err(LedgerError::unknown(
                UnknownKind::ConnectionLost,
                "answer lost",
            ));
        }
        Ok(committed)
    }

    async fn accepts_deposits(&self, account: &str) -> Result<bool, LedgerError> {
        Ok(self.state().accepting.contains(account))
    }
}

impl Ledger for FakeAuthority {
    async fn position(&self) -> Result<LedgerPosition, LedgerError> {
        let mut state = self.state();
        state.position += 1;
        Ok(LedgerPosition(state.position))
    }

    async fn outcome(
        &self,
        command: &str,
        _account: &str,
        _since: LedgerPosition,
    ) -> Result<Outcome, LedgerError> {
        Ok(self
            .state()
            .outcomes
            .get(command)
            .cloned()
            .unwrap_or(Outcome::Unseen))
    }
}
