//! The `Rail` trait: what the money path needs from any ledger (BUILD_README §6).
//!
//! Shaped by what wallet-backend's signed batch actually asks of the ledger:
//! `signed_batch/ledger.py` reads a delegation's live state (contract, key,
//! registration, nonce, creating offset); `drain.py` submits one batch and then needs
//! only the delegation nonce to reconcile. So for the money path a rail reads an
//! account's delegations and holdings, and submits a batch ([`Rail`]). What became of a
//! command, and where the ledger is now, is asked the same way for a batch and for an
//! organisation-signed action: [`Ledger`], which [`Rail`] and
//! [`crate::authority::Authority`] both build on.
//!
//! Every error a rail returns is already a [`LedgerError`]: the rail decides
//! *definitely rejected* or *outcome unknown*, so nothing above it ever sees HTTP
//! codes or Canton error text. `lg-rail` knows signing schemes (from `lg-core`), never
//! a chain's transport.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::future::Future;
use std::sync::Arc;

use thiserror::Error;

use lg_core::Amount;
use lg_core::canton_v3::{AgentSignature, Instrument, PaymentFields};

use crate::error::LedgerError;

/// The most legs one batch may carry. Provisional until we measure Canton's limits
/// (transaction size, `maxNumInputs`); C8's Daml sets no limit of its own.
pub const MAX_LEGS: usize = 50;

/// The longest reference we accept, in bytes. Canton contract ids are 138 hex
/// characters today.
pub const MAX_REF_LEN: usize = 512;

/// The longest batch id, in bytes. It becomes Canton's command id.
pub const MAX_BATCH_ID_LEN: usize = 128;

/// Which ledger a rail talks to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RailId {
    /// Canton, through C8's participant.
    Canton,
}

impl RailId {
    /// The stable name used in the database and on the wire.
    pub const fn as_str(self) -> &'static str {
        match self {
            RailId::Canton => "canton",
        }
    }
}

/// Why a reference or a batch was refused.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BatchError {
    /// A reference is empty.
    #[error("{0} is empty")]
    Empty(&'static str),
    /// A reference is too long.
    #[error("{field} is longer than {max} bytes")]
    TooLong {
        /// Which kind of reference.
        field: &'static str,
        /// Its limit.
        max: usize,
    },
    /// A reference contains a character it may not contain.
    #[error("{field} contains {found:?}, which it may not contain")]
    BadCharacter {
        /// Which kind of reference.
        field: &'static str,
        /// The first offending character.
        found: char,
    },
    /// A batch has no legs (C8's Daml: "At least one leg required").
    #[error("a batch needs at least one leg")]
    NoLegs,
    /// A batch has more than [`MAX_LEGS`] legs.
    #[error("{0} legs is more than the maximum of {MAX_LEGS}")]
    TooManyLegs(usize),
    /// Legs from more than one sender (BUILD_README §2: one organisation per batch).
    #[error("legs from more than one sender: {0} and {1}")]
    MixedSenders(String, String),
    /// The same intent appears twice.
    #[error("intent {0} appears twice")]
    DuplicateIntent(String),
    /// A registration's legs are not consecutive nonces in order. The ledger executes
    /// legs in order and each must match the delegation's next nonce.
    #[error("registration {registration}: expected nonce {expected}, found {found}")]
    NonceOutOfOrder {
        /// The registration id.
        registration: String,
        /// The nonce the previous leg makes next.
        expected: u64,
        /// The nonce this leg carries.
        found: u64,
    },
}

/// Checks a reference: non-empty, at most `max` bytes, visible ASCII only.
fn check_ref(field: &'static str, value: &str, max: usize) -> Result<(), BatchError> {
    if value.is_empty() {
        return Err(BatchError::Empty(field));
    }
    if value.len() > max {
        return Err(BatchError::TooLong { field, max });
    }
    match value.chars().find(|c| !c.is_ascii_graphic()) {
        Some(found) => Err(BatchError::BadCharacter { field, found }),
        None => Ok(()),
    }
}

/// Defines a checked reference type.
macro_rules! reference {
    ($(#[$doc:meta])* $name:ident, $label:literal, $max:expr) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(String);

        impl $name {
            /// Checks and wraps the value.
            pub fn new(value: impl Into<String>) -> Result<Self, BatchError> {
                let value = value.into();
                check_ref($label, &value, $max)?;
                Ok(Self(value))
            }

            /// The value as text.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

reference!(
    /// A contract (or other on-ledger object) to exercise or spend: a Canton contract id.
    ContractRef, "contract ref", MAX_REF_LEN
);
reference!(
    /// Our id for an intent, echoed back in results so the engine can match them.
    IntentRef, "intent ref", MAX_REF_LEN
);
reference!(
    /// Our id for a batch. It is also the command id, and so the fencing token
    /// (BUILD_README A3.1): submitting the same batch id twice must never execute twice.
    BatchId, "batch id", MAX_BATCH_ID_LEN
);

/// A position on the ledger: a Canton offset (later, an Arc block number).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LedgerPosition(pub u64);

/// One agent's delegation as the ledger sees it now. Mirrors wallet-backend's
/// `DelegationLedgerState`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delegation {
    /// The live contract. On Canton it changes with every executed payment.
    pub contract: ContractRef,
    /// The registration id: what the agent's signatures are bound to.
    pub registration_id: String,
    /// The organisation's account on this rail (Canton: its party id).
    pub user: String,
    /// Who may submit (Canton: C8's validator party).
    pub provider: String,
    /// The agent's registered key (Canton: DER hex of the public key).
    pub agent_key: String,
    /// The nonce the next payment must carry.
    pub nonce: u64,
    /// Where this instance was created, if the rail knows. Reconciliation uses it to
    /// find the update that executed the previous nonce.
    pub created_at: Option<LedgerPosition>,
}

/// A payment exactly as the agent signed it, in its signing scheme.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignedPayment {
    /// C8's signed-batch v3 message.
    CantonV3 {
        /// The signed fields.
        fields: PaymentFields,
        /// The agent's signature over their canonical message.
        signature: AgentSignature,
    },
}

impl SignedPayment {
    /// The sending organisation's account.
    pub fn sender(&self) -> &str {
        match self {
            SignedPayment::CantonV3 { fields, .. } => fields.sender.as_str(),
        }
    }

    /// The registration the signature is bound to.
    pub fn registration_id(&self) -> &str {
        match self {
            SignedPayment::CantonV3 { fields, .. } => fields.registration_id.as_str(),
        }
    }

    /// The delegation nonce this payment consumes.
    pub fn nonce(&self) -> u64 {
        match self {
            SignedPayment::CantonV3 { fields, .. } => fields.nonce.get(),
        }
    }
}

/// Something an account can spend: on Canton, one holding contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holding {
    /// The contract.
    pub contract: ContractRef,
    /// What it holds.
    pub instrument: Instrument,
    /// How much of it.
    pub amount: Amount,
}

/// One payment in a batch, with what the rail needs to execute it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leg {
    /// Our id for the intent.
    pub intent: IntentRef,
    /// The delegation contract to exercise, as read before the batch. Legs of the
    /// same delegation all carry the same contract: the ledger chains them.
    pub delegation: ContractRef,
    /// The signed payment.
    pub payment: SignedPayment,
    /// What the payment and its fees spend (Canton: the holdings reserved at
    /// admission). Empty on account-based rails.
    pub inputs: Vec<Holding>,
}

/// A batch: one organisation's legs, at most [`MAX_LEGS`], each registration's legs
/// in consecutive nonce order. Only [`Batch::new`] builds one, so every batch a rail
/// receives already meets these rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Batch {
    id: BatchId,
    legs: Vec<Leg>,
}

impl Batch {
    /// Checks the rules above and builds the batch.
    pub fn new(id: BatchId, legs: Vec<Leg>) -> Result<Self, BatchError> {
        let first = legs.first().ok_or(BatchError::NoLegs)?;
        if legs.len() > MAX_LEGS {
            return Err(BatchError::TooManyLegs(legs.len()));
        }
        let sender = first.payment.sender();
        let mut intents = HashSet::new();
        let mut next_nonce: HashMap<&str, u64> = HashMap::new();
        for leg in &legs {
            if leg.payment.sender() != sender {
                return Err(BatchError::MixedSenders(
                    sender.to_owned(),
                    leg.payment.sender().to_owned(),
                ));
            }
            if !intents.insert(&leg.intent) {
                return Err(BatchError::DuplicateIntent(leg.intent.to_string()));
            }
            let registration = leg.payment.registration_id();
            let nonce = leg.payment.nonce();
            if let Some(&expected) = next_nonce.get(registration)
                && nonce != expected
            {
                return Err(BatchError::NonceOutOfOrder {
                    registration: registration.to_owned(),
                    expected,
                    found: nonce,
                });
            }
            next_nonce.insert(registration, nonce.saturating_add(1));
        }
        Ok(Batch { id, legs })
    }

    /// The batch id (and command id).
    pub fn id(&self) -> &BatchId {
        &self.id
    }

    /// The legs, in execution order.
    pub fn legs(&self) -> &[Leg] {
        &self.legs
    }

    /// The sending organisation's account (every leg shares it).
    pub fn sender(&self) -> &str {
        self.legs[0].payment.sender()
    }
}

/// A batch the ledger committed. On Canton every leg executed (a batch is atomic).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Committed {
    /// The ledger's id for the transaction (Canton: the update id).
    pub update_id: String,
    /// Where it was committed, if the rail knows.
    pub position: Option<LedgerPosition>,
}

/// What became of a command we sent, as the ledger records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// It committed.
    Committed(Committed),
    /// The ledger refused it: nothing executed. Always *definitely rejected*.
    Rejected(LedgerError),
    /// The ledger has no answer for it yet. It may still be on its way, or it never
    /// arrived; only time, or the ledger's state, tells which.
    Unseen,
}

/// What every use of a ledger needs: where it is, and what became of a command.
pub trait Ledger: Send + Sync {
    /// Where the ledger is now. Recorded before a command is sent, so a later check
    /// knows where to start reading (the write-ahead).
    fn position(&self) -> impl Future<Output = Result<LedgerPosition, LedgerError>> + Send;

    /// What became of `command`, sent for `account` after `since`. For a batch the
    /// command is its [`BatchId`]; for an organisation-signed action, the request's id.
    fn outcome(
        &self,
        command: &str,
        account: &str,
        since: LedgerPosition,
    ) -> impl Future<Output = Result<Outcome, LedgerError>> + Send;
}

/// What the money path needs from a ledger.
///
/// Every implementation must pass the conformance suite in `lg-testkit`
/// (`lg_testkit::conformance`): above all, submitting the same [`BatchId`] twice
/// never executes twice, and a refusal is only ever reported as *definitely
/// rejected* when nothing executed.
pub trait Rail: Ledger {
    /// Which ledger this is.
    fn id(&self) -> RailId;

    /// Every live delegation `account` has granted to our provider.
    fn delegations(
        &self,
        account: &str,
    ) -> impl Future<Output = Result<Vec<Delegation>, LedgerError>> + Send;

    /// `account`'s live delegation for `registration_id`, or `None` when there is none
    /// (never registered, revoked or archived).
    fn delegation(
        &self,
        account: &str,
        registration_id: &str,
    ) -> impl Future<Output = Result<Option<Delegation>, LedgerError>> + Send {
        async move {
            let delegations = self.delegations(account).await?;
            Ok(delegations
                .into_iter()
                .filter(|d| d.registration_id == registration_id)
                .max_by_key(|d| d.nonce))
        }
    }

    /// What `account` can spend now of `instruments`: nothing locked, nothing in any
    /// other instrument.
    fn holdings(
        &self,
        account: &str,
        instruments: &[Instrument],
    ) -> impl Future<Output = Result<Vec<Holding>, LedgerError>> + Send;

    /// Submits `batch`. Either every leg executes or none does (Canton). `Ok` means
    /// committed. An error is already classified: *definitely rejected* only if
    /// nothing executed; anything uncertain, including "already submitted", is
    /// *outcome unknown*.
    fn submit(&self, batch: &Batch) -> impl Future<Output = Result<Committed, LedgerError>> + Send;
}

impl<L: Ledger> Ledger for Arc<L> {
    fn position(&self) -> impl Future<Output = Result<LedgerPosition, LedgerError>> + Send {
        L::position(self)
    }

    fn outcome(
        &self,
        command: &str,
        account: &str,
        since: LedgerPosition,
    ) -> impl Future<Output = Result<Outcome, LedgerError>> + Send {
        L::outcome(self, command, account, since)
    }
}

/// A rail shared by several users of it: one client, one token cache.
impl<R: Rail> Rail for Arc<R> {
    fn id(&self) -> RailId {
        R::id(self)
    }

    fn delegations(
        &self,
        account: &str,
    ) -> impl Future<Output = Result<Vec<Delegation>, LedgerError>> + Send {
        R::delegations(self, account)
    }

    fn holdings(
        &self,
        account: &str,
        instruments: &[Instrument],
    ) -> impl Future<Output = Result<Vec<Holding>, LedgerError>> + Send {
        R::holdings(self, account, instruments)
    }

    fn submit(&self, batch: &Batch) -> impl Future<Output = Result<Committed, LedgerError>> + Send {
        R::submit(self, batch)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use lg_core::canton_v3::{
        ExpiryMicros, Instrument, InstrumentId, Memo, Nonce, PartyId, RegistrationId, SignedFees,
    };

    /// C8's golden signature (any well-formed signature will do: batches don't verify).
    const SIG: &str = "304402207ff9b16eed62a27ba00ff3bc4539ee928934f0a4b4dc94cf31d4b8b8d70b31c502207e6c842edc6ab4236d7917ad4136dd201ac861d1620f3255fc3e1329ccc5d0fa";
    use lg_core::{Amount, Decimals, PositiveAmount};

    fn leg(intent: &str, sender: &str, registration: &str, nonce: u64) -> Leg {
        let d = Decimals::DAML_DECIMAL;
        let fields = PaymentFields {
            sender: PartyId::new(sender).unwrap(),
            provider: PartyId::new("provider").unwrap(),
            registration_id: RegistrationId::new(registration).unwrap(),
            receiver: PartyId::new("vendor").unwrap(),
            amount: PositiveAmount::new(Amount::parse("1", d).unwrap()).unwrap(),
            instrument: Instrument::new(
                PartyId::new("dso").unwrap(),
                InstrumentId::new("Amulet").unwrap(),
                d,
            )
            .unwrap(),
            fees: SignedFees::NONE,
            nonce: Nonce::new(nonce).unwrap(),
            expiry: ExpiryMicros::new(1).unwrap(),
            memo: Memo::new("test").unwrap(),
        };
        let signature = AgentSignature::from_der_hex(SIG).unwrap();
        Leg {
            intent: IntentRef::new(intent).unwrap(),
            delegation: ContractRef::new("00cid").unwrap(),
            payment: SignedPayment::CantonV3 { fields, signature },
            inputs: vec![],
        }
    }

    fn id() -> BatchId {
        BatchId::new("batch-1").unwrap()
    }

    #[test]
    fn bat_01_a_batch_needs_legs_and_has_a_limit() {
        assert_eq!(Batch::new(id(), vec![]), Err(BatchError::NoLegs));
        let many: Vec<Leg> = (0..=MAX_LEGS as u64)
            .map(|n| leg(&format!("i{n}"), "org", &format!("reg-{n}"), 0))
            .collect();
        assert_eq!(
            Batch::new(id(), many),
            Err(BatchError::TooManyLegs(MAX_LEGS + 1))
        );
    }

    #[test]
    fn bat_02_one_organisation_per_batch() {
        let legs = vec![leg("a", "org-1", "reg-1", 0), leg("b", "org-2", "reg-2", 0)];
        assert_eq!(
            Batch::new(id(), legs),
            Err(BatchError::MixedSenders("org-1".into(), "org-2".into()))
        );
    }

    #[test]
    fn bat_03_no_intent_twice() {
        let legs = vec![leg("a", "org", "reg-1", 0), leg("a", "org", "reg-2", 0)];
        assert_eq!(
            Batch::new(id(), legs),
            Err(BatchError::DuplicateIntent("a".into()))
        );
    }

    #[test]
    fn bat_04_a_registrations_legs_are_consecutive_nonces_in_order() {
        let ok = vec![
            leg("a", "org", "reg-1", 4),
            leg("b", "org", "reg-2", 0),
            leg("c", "org", "reg-1", 5),
            leg("d", "org", "reg-1", 6),
        ];
        let batch = Batch::new(id(), ok).unwrap();
        assert_eq!(batch.legs().len(), 4);
        assert_eq!(batch.sender(), "org");

        let gap = vec![leg("a", "org", "reg-1", 4), leg("b", "org", "reg-1", 6)];
        assert_eq!(
            Batch::new(id(), gap),
            Err(BatchError::NonceOutOfOrder {
                registration: "reg-1".into(),
                expected: 5,
                found: 6
            })
        );
        let backwards = vec![leg("a", "org", "reg-1", 5), leg("b", "org", "reg-1", 4)];
        assert!(matches!(
            Batch::new(id(), backwards),
            Err(BatchError::NonceOutOfOrder { .. })
        ));
    }

    #[test]
    fn bat_05_references_are_checked() {
        assert_eq!(BatchId::new(""), Err(BatchError::Empty("batch id")));
        assert!(matches!(
            BatchId::new("x".repeat(MAX_BATCH_ID_LEN + 1)),
            Err(BatchError::TooLong { .. })
        ));
        assert!(matches!(
            ContractRef::new("00 cid"),
            Err(BatchError::BadCharacter { found: ' ', .. })
        ));
        assert!(ContractRef::new("00a1b2c3").is_ok());
        assert_eq!(RailId::Canton.as_str(), "canton");
    }
}
