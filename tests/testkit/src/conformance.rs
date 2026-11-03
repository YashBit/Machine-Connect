//! The conformance suite: what every [`Rail`] must do (BUILD_README rule 1 and §6).
//!
//! Each check is an async function over a [`Harness`], so the same suite runs against
//! `FakeRail` (level L2) today and against `lg-canton` on LocalNet (level L4) later. A
//! check panics when the rail breaks the rule. What a rail executed is observed only
//! through [`Rail::delegation`]'s nonce, which is how reconciliation sees it too.
//!
//! Agents sign with [`TestAgentKey`] (`k256` directly, not `lg-core`'s signer), so the
//! rail under test always checks a signature made by independent code.

use std::future::Future;

use lg_core::canton_v3::{
    ExpiryMicros, Instrument, Memo, Nonce, PartyId, PaymentFields, RegistrationId, SignedFees,
    canonical_message,
};
use lg_core::{Amount, PositiveAmount};
use lg_rail::{
    Batch, BatchId, ContractRef, Delegation, IntentRef, LedgerError, Leg, Rail, RejectionKind,
    SignedPayment,
};

use crate::agent_key::TestAgentKey;

/// Five minutes, the default payment expiry (BUILD_README §2), in microseconds.
pub const FIVE_MINUTES_MICROS: i64 = 5 * 60 * 1_000_000;

/// What a test environment provides so the suite can run against its rail.
pub trait Harness: Sync {
    /// The rail under test.
    type R: Rail;

    /// The rail under test.
    fn rail(&self) -> &Self::R;

    /// Registers a new agent for organisation `user`: a fresh key and a fresh
    /// registration. Returns the live delegation and the agent's key.
    fn register_agent(&self, user: &str)
    -> impl Future<Output = (Delegation, TestAgentKey)> + Send;

    /// Revokes a registration.
    fn revoke(&self, registration_id: &str) -> impl Future<Output = ()> + Send;

    /// The instrument test payments use.
    fn instrument(&self) -> Instrument;

    /// Ledger time now, in microseconds since the epoch.
    fn now_micros(&self) -> i64;

    /// Inputs a payment from `user` should spend (Canton: holdings). None by default.
    fn inputs(&self, _user: &str) -> impl Future<Output = Vec<ContractRef>> + Send {
        async { Vec::new() }
    }
}

/// Builds a signed leg the way the SDK would: the delegation's user, provider and
/// registration, the given receiver and nonce, a memo, five minutes to live.
pub fn signed_leg<H: Harness>(
    h: &H,
    intent: &str,
    delegation: &Delegation,
    key: &TestAgentKey,
    receiver: &str,
    nonce: u64,
) -> Leg {
    signed_leg_expiring(
        h,
        intent,
        delegation,
        key,
        receiver,
        nonce,
        h.now_micros() + FIVE_MINUTES_MICROS,
    )
}

/// Like [`signed_leg`], with an explicit expiry.
pub fn signed_leg_expiring<H: Harness>(
    h: &H,
    intent: &str,
    delegation: &Delegation,
    key: &TestAgentKey,
    receiver: &str,
    nonce: u64,
    expiry_micros: i64,
) -> Leg {
    let instrument = h.instrument();
    let fields = PaymentFields {
        sender: PartyId::new(delegation.user.as_str()).expect("user is a party id"),
        provider: PartyId::new(delegation.provider.as_str()).expect("provider is a party id"),
        registration_id: RegistrationId::new(delegation.registration_id.as_str())
            .expect("valid registration id"),
        receiver: PartyId::new(receiver).expect("receiver is a party id"),
        amount: PositiveAmount::new(Amount::from_units(10_000_000_000).expect("1.0"))
            .expect("above zero"),
        instrument,
        fees: SignedFees::NONE,
        nonce: Nonce::new(nonce).expect("nonce in range"),
        expiry: ExpiryMicros::new(expiry_micros).expect("expiry above zero"),
        memo: Memo::new(format!("conformance {intent}")).expect("valid memo"),
    };
    let signature = key.sign(canonical_message(&fields).as_bytes());
    Leg {
        intent: IntentRef::new(intent).expect("valid intent ref"),
        delegation: delegation.contract.clone(),
        payment: SignedPayment::CantonV3 { fields, signature },
        inputs: Vec::new(),
    }
}

fn batch(id: &str, legs: Vec<Leg>) -> Batch {
    Batch::new(BatchId::new(id).expect("valid batch id"), legs).expect("valid batch")
}

async fn nonce_of<H: Harness>(h: &H, registration_id: &str) -> Option<u64> {
    h.rail()
        .delegation(registration_id)
        .await
        .expect("delegation read")
        .map(|d| d.nonce)
}

fn assert_rejected(
    result: Result<lg_rail::Committed, LedgerError>,
    kind: RejectionKind,
    what: &str,
) {
    match result {
        Err(LedgerError::DefinitelyRejected { kind: k, .. }) => assert_eq!(k, kind, "{what}"),
        other => panic!("{what}: expected definitely rejected ({kind}), got {other:?}"),
    }
}

/// CNF-01: a valid batch commits; the delegation's nonce moves by one and it gets a new
/// contract.
pub async fn cnf_01_a_valid_batch_commits_and_moves_the_nonce<H: Harness>(h: &H) {
    let (d, key) = h.register_agent("org-cnf1").await;
    let leg = signed_leg(h, "cnf1-a", &d, &key, "vendor-a", d.nonce);
    let committed = h
        .rail()
        .submit(&batch("cnf1", vec![leg]))
        .await
        .expect("commits");
    assert!(!committed.update_id.is_empty());
    let after = h
        .rail()
        .delegation(&d.registration_id)
        .await
        .expect("read")
        .expect("still live");
    assert_eq!(after.nonce, d.nonce + 1);
    assert_ne!(after.contract, d.contract, "the delegation is recreated");
}

/// CNF-02: a wrong nonce is definitely rejected and changes nothing.
pub async fn cnf_02_a_wrong_nonce_is_rejected_and_changes_nothing<H: Harness>(h: &H) {
    let (d, key) = h.register_agent("org-cnf2").await;
    let leg = signed_leg(h, "cnf2-a", &d, &key, "vendor-a", d.nonce + 1);
    assert_rejected(
        h.rail().submit(&batch("cnf2", vec![leg])).await,
        RejectionKind::LedgerRule,
        "wrong nonce",
    );
    assert_eq!(nonce_of(h, &d.registration_id).await, Some(d.nonce));
}

/// CNF-03: a signature from another key is definitely rejected and changes nothing.
pub async fn cnf_03_a_bad_signature_is_rejected_and_changes_nothing<H: Harness>(h: &H) {
    let (d, _key) = h.register_agent("org-cnf3").await;
    let (_other, stranger) = h.register_agent("org-cnf3-stranger").await;
    let leg = signed_leg(h, "cnf3-a", &d, &stranger, "vendor-a", d.nonce);
    assert_rejected(
        h.rail().submit(&batch("cnf3", vec![leg])).await,
        RejectionKind::LedgerRule,
        "bad signature",
    );
    assert_eq!(nonce_of(h, &d.registration_id).await, Some(d.nonce));
}

/// CNF-04: resubmitting a batch that committed never executes it again, and is never
/// reported as *definitely rejected* (that would release money that moved).
pub async fn cnf_04_resubmitting_a_committed_batch_never_executes_twice<H: Harness>(h: &H) {
    let (d, key) = h.register_agent("org-cnf4").await;
    let b = batch(
        "cnf4",
        vec![signed_leg(h, "cnf4-a", &d, &key, "vendor-a", d.nonce)],
    );
    h.rail().submit(&b).await.expect("first submission commits");
    match h.rail().submit(&b).await {
        Ok(_) => {}
        Err(e) => assert!(
            !e.nothing_happened(),
            "a repeat must not claim nothing happened: {e}"
        ),
    }
    assert_eq!(
        nonce_of(h, &d.registration_id).await,
        Some(d.nonce + 1),
        "executed exactly once"
    );
}

/// CNF-05: after revocation the delegation is gone, and a payment naming its old
/// contract is definitely rejected as stale.
pub async fn cnf_05_a_revoked_delegation_is_gone_and_its_contract_rejected<H: Harness>(h: &H) {
    let (d, key) = h.register_agent("org-cnf5").await;
    h.revoke(&d.registration_id).await;
    assert_eq!(nonce_of(h, &d.registration_id).await, None);
    let leg = signed_leg(h, "cnf5-a", &d, &key, "vendor-a", d.nonce);
    assert_rejected(
        h.rail().submit(&batch("cnf5", vec![leg])).await,
        RejectionKind::StaleContract,
        "revoked",
    );
}

/// CNF-06: a batch is all or nothing. One bad leg rejects the batch and the good legs
/// do not execute.
pub async fn cnf_06_a_batch_is_all_or_nothing<H: Harness>(h: &H) {
    let (good, good_key) = h.register_agent("org-cnf6").await;
    let (bad, bad_key) = h.register_agent("org-cnf6").await;
    let legs = vec![
        signed_leg(h, "cnf6-good", &good, &good_key, "vendor-a", good.nonce),
        signed_leg(h, "cnf6-bad", &bad, &bad_key, "vendor-a", bad.nonce + 7),
    ];
    assert_rejected(
        h.rail().submit(&batch("cnf6", legs)).await,
        RejectionKind::LedgerRule,
        "one bad leg",
    );
    assert_eq!(
        nonce_of(h, &good.registration_id).await,
        Some(good.nonce),
        "the good leg did not run"
    );
}

/// CNF-07: legs of one delegation chain inside a batch: both name the contract read
/// before the batch, and both execute in nonce order.
pub async fn cnf_07_legs_of_one_delegation_chain_in_a_batch<H: Harness>(h: &H) {
    let (d, key) = h.register_agent("org-cnf7").await;
    let legs = vec![
        signed_leg(h, "cnf7-a", &d, &key, "vendor-a", d.nonce),
        signed_leg(h, "cnf7-b", &d, &key, "vendor-b", d.nonce + 1),
    ];
    h.rail()
        .submit(&batch("cnf7", legs))
        .await
        .expect("both legs commit");
    assert_eq!(nonce_of(h, &d.registration_id).await, Some(d.nonce + 2));
}

/// CNF-08: an expired payment is definitely rejected.
pub async fn cnf_08_an_expired_payment_is_rejected<H: Harness>(h: &H) {
    let (d, key) = h.register_agent("org-cnf8").await;
    let leg = signed_leg_expiring(
        h,
        "cnf8-a",
        &d,
        &key,
        "vendor-a",
        d.nonce,
        h.now_micros() - 1,
    );
    assert_rejected(
        h.rail().submit(&batch("cnf8", vec![leg])).await,
        RejectionKind::LedgerRule,
        "expired",
    );
    assert_eq!(nonce_of(h, &d.registration_id).await, Some(d.nonce));
}

/// Runs the whole suite.
pub async fn run_all<H: Harness>(h: &H) {
    cnf_01_a_valid_batch_commits_and_moves_the_nonce(h).await;
    cnf_02_a_wrong_nonce_is_rejected_and_changes_nothing(h).await;
    cnf_03_a_bad_signature_is_rejected_and_changes_nothing(h).await;
    cnf_04_resubmitting_a_committed_batch_never_executes_twice(h).await;
    cnf_05_a_revoked_delegation_is_gone_and_its_contract_rejected(h).await;
    cnf_06_a_batch_is_all_or_nothing(h).await;
    cnf_07_legs_of_one_delegation_chain_in_a_batch(h).await;
    cnf_08_an_expired_payment_is_rejected(h).await;
}
