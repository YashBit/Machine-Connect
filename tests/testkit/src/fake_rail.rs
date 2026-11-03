//! `FakeRail`: an in-memory ledger that behaves like Canton with C8's
//! `SignedTransferDelegation`, for tests at level L2 (`docs/scenarios.md`).
//!
//! It enforces the rules of `Cantor8.SignedBatch` (v119) that matter to the money
//! path: the leg's delegation contract must be live; the signature must verify over
//! the canonical message built from the *delegation's* user, provider and
//! registration (as the Daml does); the nonce must be the delegation's; the payment
//! must not have expired; the sender can't pay itself. A batch executes all legs or
//! none, and legs of one delegation chain inside the batch. Every executed payment
//! recreates its delegation with a new contract and `nonce + 1`.
//!
//! Like Canton, resubmitting a batch id that already committed is refused as a
//! duplicate, which a rail must report as *outcome unknown*, never *rejected*.
//!
//! Faults can be scripted: refuse the next submission, lose its answer before or after
//! it commits, or fail the next read. That is how the drain and reconciliation get
//! tested against every way a submission can end (milestone 7).
//!
//! Not modelled: holdings and balances, fees and fee legs, the memo-equals-reason
//! check, and registry context. Those are tested where they are built.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use lg_core::canton_v3::{
    AgentPublicKey, CantonV3, Instrument, InstrumentId, PartyId, PaymentFields, RegistrationId,
};
use lg_core::{Decimals, SigningScheme};
use lg_rail::{
    Batch, BatchId, Committed, ContractRef, Delegation, IntentRef, LedgerError, LedgerPosition,
    Rail, RailId, RejectionKind, SignedPayment, UnknownKind,
};

use crate::agent_key::TestAgentKey;
use crate::conformance::Harness;

/// A failure to inject into the next submission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubmitFault {
    /// Refuse the submission before anything executes.
    Reject(RejectionKind),
    /// Lose the answer before the batch commits (a timeout on the way in).
    UnknownBeforeCommit(UnknownKind),
    /// Commit the batch, then lose the answer (a timeout on the way back). The money
    /// moved, but the caller can't know it.
    UnknownAfterCommit(UnknownKind),
}

#[derive(Debug, Clone)]
struct Live {
    contract: ContractRef,
    user: PartyId,
    provider: PartyId,
    registration_id: RegistrationId,
    key: AgentPublicKey,
    nonce: u64,
    created_at: LedgerPosition,
}

#[derive(Debug, Default)]
struct State {
    time_micros: i64,
    position: u64,
    contracts: u64,
    /// Live delegations by registration id.
    live: HashMap<String, Live>,
    /// Batch ids that committed, and what they returned.
    committed: HashMap<BatchId, Committed>,
    /// Every executed intent, in order: the ground truth tests compare against.
    executed: Vec<IntentRef>,
    submit_faults: VecDeque<SubmitFault>,
    read_faults: VecDeque<LedgerError>,
}

impl State {
    fn next_contract(&mut self) -> ContractRef {
        self.contracts += 1;
        ContractRef::new(format!("00fake{:08}", self.contracts)).expect("valid contract ref")
    }

    fn next_position(&mut self) -> LedgerPosition {
        self.position += 1;
        LedgerPosition(self.position)
    }
}

/// An in-memory Canton-like ledger. See the module docs.
#[derive(Debug)]
pub struct FakeRail {
    provider: PartyId,
    state: Mutex<State>,
    agents: AtomicU64,
}

fn rejected(kind: RejectionKind, detail: &str) -> LedgerError {
    LedgerError::rejected(kind, detail)
}

impl FakeRail {
    /// A ledger whose provider is `provider`, at ledger time 1 000 000 µs.
    pub fn new(provider: &str) -> Self {
        FakeRail {
            provider: PartyId::new(provider).expect("valid provider party id"),
            state: Mutex::new(State {
                time_micros: 1_000_000,
                ..State::default()
            }),
            agents: AtomicU64::new(0),
        }
    }

    /// The provider party.
    pub fn provider(&self) -> &str {
        self.provider.as_str()
    }

    /// Creates a delegation (what the organisation signs at registration).
    pub fn register(&self, user: &str, registration_id: &str, key: &AgentPublicKey) -> Delegation {
        let mut s = self.state.lock().expect("state lock");
        let contract = s.next_contract();
        let created_at = s.next_position();
        let live = Live {
            contract,
            user: PartyId::new(user).expect("valid user party id"),
            provider: self.provider.clone(),
            registration_id: RegistrationId::new(registration_id).expect("valid registration id"),
            key: key.clone(),
            nonce: 0,
            created_at,
        };
        let view = view(&live);
        s.live.insert(registration_id.to_owned(), live);
        view
    }

    /// Archives a delegation (what the organisation's revoke does).
    pub fn revoke(&self, registration_id: &str) {
        let mut s = self.state.lock().expect("state lock");
        s.live.remove(registration_id);
        s.next_position();
    }

    /// Sets ledger time, in microseconds since the epoch.
    pub fn set_time_micros(&self, micros: i64) {
        self.state.lock().expect("state lock").time_micros = micros;
    }

    /// Ledger time, in microseconds since the epoch.
    pub fn time_micros(&self) -> i64 {
        self.state.lock().expect("state lock").time_micros
    }

    /// Makes the next submission fail this way (faults queue in order).
    pub fn fail_next_submit(&self, fault: SubmitFault) {
        self.state
            .lock()
            .expect("state lock")
            .submit_faults
            .push_back(fault);
    }

    /// Makes the next delegation read fail with `error`.
    pub fn fail_next_read(&self, error: LedgerError) {
        self.state
            .lock()
            .expect("state lock")
            .read_faults
            .push_back(error);
    }

    /// Every intent that executed, in order.
    pub fn executed(&self) -> Vec<IntentRef> {
        self.state.lock().expect("state lock").executed.clone()
    }

    /// Validates and applies the batch on a copy; commits the copy only if every leg
    /// passes. Returns the new live set and the executed intents.
    fn execute(
        &self,
        s: &State,
        batch: &Batch,
    ) -> Result<(HashMap<String, Live>, Vec<IntentRef>), LedgerError> {
        let mut live = s.live.clone();
        // The contract each delegation had when the batch started: legs name it.
        let mut by_contract: HashMap<ContractRef, String> = live
            .iter()
            .map(|(registration, l)| (l.contract.clone(), registration.clone()))
            .collect();
        let mut executed = Vec::new();
        let mut contracts = s.contracts;
        for leg in batch.legs() {
            let SignedPayment::CantonV3 { fields, signature } = &leg.payment;
            let registration = by_contract
                .get(&leg.delegation)
                .cloned()
                .ok_or_else(|| rejected(RejectionKind::StaleContract, "CONTRACT_NOT_FOUND"))?;
            let d = live
                .get_mut(&registration)
                .ok_or_else(|| rejected(RejectionKind::StaleContract, "CONTRACT_NOT_FOUND"))?;
            if d.provider != self.provider {
                return Err(rejected(
                    RejectionKind::LedgerRule,
                    "Delegation provider mismatch",
                ));
            }
            if fields.nonce.get() != d.nonce {
                return Err(rejected(
                    RejectionKind::LedgerRule,
                    &format!(
                        "Nonce mismatch: expected {}, got {}",
                        d.nonce,
                        fields.nonce.get()
                    ),
                ));
            }
            if s.time_micros > fields.expiry.get() {
                return Err(rejected(RejectionKind::LedgerRule, "Intent expired"));
            }
            // The Daml rebuilds the message from the delegation's own user, provider and
            // registration, not from what the leg claims.
            let as_ledger_sees_it = PaymentFields {
                sender: d.user.clone(),
                provider: d.provider.clone(),
                registration_id: d.registration_id.clone(),
                ..fields.clone()
            };
            if CantonV3::verify(&d.key, &as_ledger_sees_it, signature).is_err() {
                return Err(rejected(
                    RejectionKind::LedgerRule,
                    "Invalid intent signature",
                ));
            }
            if fields.receiver == d.user {
                return Err(rejected(
                    RejectionKind::LedgerRule,
                    "Sender cannot be receiver",
                ));
            }
            d.nonce += 1;
            contracts += 1;
            d.contract =
                ContractRef::new(format!("00fake{contracts:08}")).expect("valid contract ref");
            // Later legs still name the batch-start contract; keep it pointing here.
            by_contract.insert(leg.delegation.clone(), registration);
            executed.push(leg.intent.clone());
        }
        Ok((live, executed))
    }
}

fn view(l: &Live) -> Delegation {
    Delegation {
        contract: l.contract.clone(),
        registration_id: l.registration_id.as_str().to_owned(),
        user: l.user.as_str().to_owned(),
        provider: l.provider.as_str().to_owned(),
        agent_key: l.key.to_der_hex(),
        nonce: l.nonce,
        created_at: Some(l.created_at),
    }
}

impl Rail for FakeRail {
    fn id(&self) -> RailId {
        RailId::Canton
    }

    async fn delegation(&self, registration_id: &str) -> Result<Option<Delegation>, LedgerError> {
        let mut s = self.state.lock().expect("state lock");
        if let Some(error) = s.read_faults.pop_front() {
            return Err(error);
        }
        Ok(s.live.get(registration_id).map(view))
    }

    async fn submit(&self, batch: &Batch) -> Result<Committed, LedgerError> {
        let mut s = self.state.lock().expect("state lock");
        let fault = s.submit_faults.pop_front();
        match &fault {
            Some(SubmitFault::Reject(kind)) => return Err(rejected(*kind, "injected")),
            Some(SubmitFault::UnknownBeforeCommit(kind)) => {
                return Err(LedgerError::unknown(*kind, "injected, before commit"));
            }
            _ => {}
        }
        if s.committed.contains_key(batch.id()) {
            return Err(LedgerError::unknown(
                UnknownKind::Duplicate,
                "DUPLICATE_COMMAND",
            ));
        }
        let (live, executed) = self.execute(&s, batch)?;
        let contracts_used = executed.len() as u64;
        s.live = live;
        s.contracts += contracts_used;
        let position = s.next_position();
        let committed = Committed {
            update_id: format!("fake-update-{}", position.0),
            position: Some(position),
        };
        s.executed.extend(executed);
        s.committed.insert(batch.id().clone(), committed.clone());
        if let Some(SubmitFault::UnknownAfterCommit(kind)) = fault {
            return Err(LedgerError::unknown(kind, "injected, after commit"));
        }
        Ok(committed)
    }
}

/// `FakeRail` is its own harness: fresh agents get deterministic keys (the n-th agent's
/// key is [`TestAgentKey::from_index`]`(n)`) and registrations `reg-n`.
impl Harness for FakeRail {
    type R = FakeRail;

    fn rail(&self) -> &FakeRail {
        self
    }

    async fn register_agent(&self, user: &str) -> (Delegation, TestAgentKey) {
        let n = self.agents.fetch_add(1, Ordering::Relaxed) + 1;
        let key = TestAgentKey::from_index(n);
        let delegation = self.register(user, &format!("reg-{n}"), &key.public_key());
        (delegation, key)
    }

    async fn revoke(&self, registration_id: &str) {
        FakeRail::revoke(self, registration_id);
    }

    fn instrument(&self) -> Instrument {
        Instrument::new(
            PartyId::new("dso").expect("valid party id"),
            InstrumentId::new("Amulet").expect("valid instrument id"),
            Decimals::DAML_DECIMAL,
        )
        .expect("CC has 10 decimals")
    }

    fn now_micros(&self) -> i64 {
        self.time_micros()
    }
}
