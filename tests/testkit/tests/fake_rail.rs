//! FakeRail passes the conformance suite (CNF), and its scripted faults behave as the
//! drain and reconciliation tests will rely on (FAK).

#![allow(clippy::unwrap_used, missing_docs)]

use lg_rail::{Batch, BatchId, LedgerError, Rail, RejectionKind, UnknownKind};
use lg_testkit::conformance::{self, Harness, signed_leg};
use lg_testkit::{FakeRail, SubmitFault};

fn rail() -> FakeRail {
    FakeRail::new("c8-validator")
}

fn batch(id: &str, legs: Vec<lg_rail::Leg>) -> Batch {
    Batch::new(BatchId::new(id).unwrap(), legs).unwrap()
}

#[tokio::test]
async fn cnf_01_fake_rail_commits_a_valid_batch() {
    conformance::cnf_01_a_valid_batch_commits_and_moves_the_nonce(&rail()).await;
}

#[tokio::test]
async fn cnf_02_fake_rail_rejects_a_wrong_nonce() {
    conformance::cnf_02_a_wrong_nonce_is_rejected_and_changes_nothing(&rail()).await;
}

#[tokio::test]
async fn cnf_03_fake_rail_rejects_a_bad_signature() {
    conformance::cnf_03_a_bad_signature_is_rejected_and_changes_nothing(&rail()).await;
}

#[tokio::test]
async fn cnf_04_fake_rail_never_executes_a_batch_twice() {
    conformance::cnf_04_resubmitting_a_committed_batch_never_executes_twice(&rail()).await;
}

#[tokio::test]
async fn cnf_05_fake_rail_forgets_revoked_delegations() {
    conformance::cnf_05_a_revoked_delegation_is_gone_and_its_contract_rejected(&rail()).await;
}

#[tokio::test]
async fn cnf_06_fake_rail_batches_are_all_or_nothing() {
    conformance::cnf_06_a_batch_is_all_or_nothing(&rail()).await;
}

#[tokio::test]
async fn cnf_07_fake_rail_chains_legs_of_one_delegation() {
    conformance::cnf_07_legs_of_one_delegation_chain_in_a_batch(&rail()).await;
}

#[tokio::test]
async fn cnf_08_fake_rail_rejects_expired_payments() {
    conformance::cnf_08_an_expired_payment_is_rejected(&rail()).await;
}

#[tokio::test]
async fn conformance_suite_runs_whole_on_one_ledger() {
    conformance::run_all(&rail()).await;
}

#[tokio::test]
async fn fak_01_an_answer_lost_after_commit_still_moved_the_money() {
    let r = rail();
    let (d, key) = r.register_agent("org").await;
    let b = batch(
        "b1",
        vec![signed_leg(&r, "i1", &d, &key, "vendor", d.nonce)],
    );
    r.fail_next_submit(SubmitFault::UnknownAfterCommit(UnknownKind::Timeout));
    let error = r.submit(&b).await.unwrap_err();
    assert!(!error.nothing_happened());
    // The money moved: the nonce is the truth reconciliation reads.
    assert_eq!(
        r.delegation(&d.user, &d.registration_id)
            .await
            .unwrap()
            .unwrap()
            .nonce,
        d.nonce + 1
    );
    assert_eq!(r.executed().len(), 1);
    // Trying the same batch again is a duplicate: unknown, never a second payment.
    let again = r.submit(&b).await.unwrap_err();
    assert!(matches!(
        again,
        LedgerError::OutcomeUnknown {
            kind: UnknownKind::Duplicate,
            ..
        }
    ));
    assert_eq!(r.executed().len(), 1);
}

#[tokio::test]
async fn fak_02_an_answer_lost_before_commit_moved_nothing() {
    let r = rail();
    let (d, key) = r.register_agent("org").await;
    let b = batch(
        "b1",
        vec![signed_leg(&r, "i1", &d, &key, "vendor", d.nonce)],
    );
    r.fail_next_submit(SubmitFault::UnknownBeforeCommit(
        UnknownKind::ConnectionLost,
    ));
    assert!(!r.submit(&b).await.unwrap_err().nothing_happened());
    assert_eq!(
        r.delegation(&d.user, &d.registration_id)
            .await
            .unwrap()
            .unwrap()
            .nonce,
        d.nonce
    );
    // The same batch can still go through: it never reached the ledger.
    r.submit(&b).await.unwrap();
    assert_eq!(r.executed().len(), 1);
}

#[tokio::test]
async fn fak_03_an_injected_rejection_moves_nothing() {
    let r = rail();
    let (d, key) = r.register_agent("org").await;
    let b = batch(
        "b1",
        vec![signed_leg(&r, "i1", &d, &key, "vendor", d.nonce)],
    );
    r.fail_next_submit(SubmitFault::Reject(RejectionKind::Busy));
    assert!(r.submit(&b).await.unwrap_err().nothing_happened());
    assert!(r.executed().is_empty());
}

#[tokio::test]
async fn fak_04_a_failed_read_fails_once() {
    let r = rail();
    let (d, _key) = r.register_agent("org").await;
    r.fail_next_read(LedgerError::unknown(UnknownKind::Timeout, "slow"));
    assert!(r.delegation(&d.user, &d.registration_id).await.is_err());
    assert!(
        r.delegation(&d.user, &d.registration_id)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn fak_05_the_sender_cannot_pay_itself() {
    let r = rail();
    let (d, key) = r.register_agent("org").await;
    let b = batch("b1", vec![signed_leg(&r, "i1", &d, &key, "org", d.nonce)]);
    assert!(matches!(
        r.submit(&b).await,
        Err(LedgerError::DefinitelyRejected {
            kind: RejectionKind::LedgerRule,
            ..
        })
    ));
}
