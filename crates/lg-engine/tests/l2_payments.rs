//! L2: sending admitted payments and settling them (milestone 9, ADR 0010), against a real
//! Postgres 18 and a scripted ledger with injected faults ([`FakeRail`]). Each test gets a
//! fresh database holding the key scenario's research firm (`common::Firm`).
//!
//! A worker that dies is a `send_due` cut off while the ledger never answers.
//!
//! Start the database first: `docker compose -f dev/compose.yml up -d --wait`
//! (`dev/README.md`).

#![allow(clippy::unwrap_used, missing_docs)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{Agent, Firm, admitted, new_id, sign_as, status};
use lg_core::{Amount, PaymentId, PaymentStatus, Reason};
use lg_engine::payments::{Payments, Settings};
use lg_rail::{LedgerError, Rail, RejectionKind, UnknownKind};
use lg_store::{PgPool, agents};
use lg_testkit::db::{cc, leases_run_out};
use lg_testkit::{FakeRail, SubmitFault};

/// Longer than any test: a lease ends when the test says so ([`leases_run_out`]).
const LEASE: Duration = Duration::from_secs(150);
/// A give-up age no test's batch reaches.
const NEVER: Duration = Duration::from_secs(3600);

fn worker(firm: &Firm, give_up_after: Duration) -> Payments<Arc<FakeRail>> {
    let settings = Settings {
        lease: LEASE,
        recheck: Duration::from_millis(1),
        give_up_after,
        instance: "test-worker".to_owned(),
    };
    Payments::new(firm.pool.clone(), firm.rail.clone(), settings)
}

/// Has `worker` send what waits, and stops it once the batch has left it, before any
/// answer: the ledger must be told to stay silent.
async fn dies_sending(firm: &Firm, worker: &Payments<Arc<FakeRail>>) {
    let sent = firm.rail.submissions().len();
    let has_left = async {
        while firm.rail.submissions().len() == sent {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    };
    tokio::select! {
        answered = worker.send_due() => panic!("the ledger answered: {answered:?}"),
        () = has_left => {}
    }
}

/// Admits a payment of `whole` CC by the firm's own agent.
async fn pay(firm: &Firm, whole: i128, nonce: u64) -> PaymentId {
    let payment = firm.sign(firm.payment(&whole.to_string(), nonce, &format!("invoice {nonce}")));
    let id = payment.payment_id.clone();
    let answer = firm.admission(Vec::new()).submit_payment(payment).await;
    assert_eq!(answer, Ok(admitted(nonce + 1)));
    id
}

/// Admits a payment of `whole` CC by another of its agents.
async fn pay_as(firm: &Firm, agent: &Agent, whole: i128, nonce: u64) -> PaymentId {
    let mut payment = firm.payment(&whole.to_string(), nonce, &format!("invoice {nonce}"));
    payment.registration_id = agent.registration_id.clone();
    let payment = sign_as(&agent.key, payment, new_id());
    let id = payment.payment_id.clone();
    let answer = firm.admission(Vec::new()).submit_payment(payment).await;
    assert_eq!(answer, Ok(admitted(nonce + 1)));
    id
}

/// Where a payment stands: its intent's state and drop reason.
async fn state(firm: &Firm, id: &PaymentId) -> (String, Option<String>) {
    sqlx::query_as("SELECT status, drop_reason FROM intents WHERE idempotency_key = $1")
        .bind(id.as_str())
        .fetch_one(&firm.pool)
        .await
        .unwrap()
}

fn is(status: &str) -> (String, Option<String>) {
    (status.to_owned(), None)
}

fn dropped(reason: Reason) -> (String, Option<String>) {
    ("dropped".to_owned(), Some(reason.code().to_owned()))
}

/// How many reservations stand in each state: reserved, consumed, released, replaced.
async fn reservations(firm: &Firm) -> [i64; 4] {
    let mut counts = [0; 4];
    for (count, status) in counts
        .iter_mut()
        .zip(["reserved", "consumed", "released", "replaced"])
    {
        *count = sqlx::query_scalar("SELECT count(*) FROM reservations WHERE status = $1")
            .bind(status)
            .fetch_one(&firm.pool)
            .await
            .unwrap();
    }
    counts
}

/// What the agent's budget has used of its rolling day.
async fn used(firm: &Firm) -> Amount {
    let mut conn = firm.pool.acquire().await.unwrap();
    lg_store::budgets::used_in_window(&mut conn, firm.world.budget)
        .await
        .unwrap()
}

/// What the ledger says the firm holds, in CC.
async fn balance(firm: &Firm) -> Amount {
    firm.rail
        .holdings(&firm.sender, &[common::instrument("Amulet")])
        .await
        .unwrap()
        .iter()
        .fold(Amount::ZERO, |sum, holding| {
            sum.checked_add(holding.amount).unwrap()
        })
}

/// Runs the worker until a pass moves nothing.
async fn run_dry(worker: &Payments<Arc<FakeRail>>) {
    for _ in 0..100 {
        if worker.send_due().await.unwrap() == lg_engine::chore::Progress::default() {
            return;
        }
    }
    panic!("the worker never ran out of work");
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn drn_01_an_admitted_payment_is_sent_and_settles(pool: PgPool) {
    let firm = Firm::with_holdings(&pool, &[50]).await;
    let worker = worker(&firm, NEVER);
    let id = pay(&firm, 10, 0).await;

    let pass = worker.send_due().await.unwrap();
    assert_eq!((pass.done, pass.trouble), (1, None));
    assert_eq!(state(&firm, &id).await, is("executed"));
    assert_eq!(reservations(&firm).await, [0, 1, 0, 0]);
    assert_eq!(used(&firm).await, cc(10));
    // The money moved once, and the change came back.
    assert_eq!(firm.rail.executed().len(), 1);
    assert_eq!(balance(&firm).await, cc(40));
    // The agent is told, and its next payment signs the next nonce.
    let admission = firm.admission(Vec::new());
    assert_eq!(
        status(&firm, &admission, &id).await.status,
        PaymentStatus::Settled
    );
    let next = pay(&firm, 30, 1).await;
    run_dry(&worker).await;
    assert_eq!(state(&firm, &next).await, is("executed"));
    assert_eq!(balance(&firm).await, cc(10));
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn drn_02_a_batch_is_one_organisations_payments_each_agents_in_nonce_order(pool: PgPool) {
    let firm = Firm::new(&pool).await;
    let second = firm.add_agent(8).await;
    for nonce in 0..3 {
        pay(&firm, 1, nonce).await;
        pay_as(&firm, &second, 2, nonce).await;
    }
    // Another firm, with its own ledger account.
    let other = Firm::beside(&firm).await;
    let theirs = pay(&other, 5, 0).await;

    run_dry(&worker(&firm, NEVER)).await;
    let mut batches = firm.rail.submissions();
    batches.sort_unstable();
    assert_eq!(batches, [1, 6]);
    assert_eq!(firm.rail.executed().len(), 7);
    assert_eq!(state(&other, &theirs).await, is("executed"));
    assert_eq!(balance(&firm).await, cc(1000 - 9));
    assert_eq!(balance(&other).await, cc(1000 - 5));
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn drn_03_a_payment_the_ledger_refuses_is_found_and_dropped_and_the_others_settle(
    pool: PgPool,
) {
    let firm = Firm::new(&pool).await;
    // The second agent's delegation has another key on the ledger, so every payment it
    // signs breaks a ledger rule there.
    let second = firm.add_agent(8).await;
    firm.rail.revoke(&second.registration_id);
    firm.rail.register(
        &firm.sender,
        &second.registration_id,
        &lg_testkit::TestAgentKey::from_index(99).public_key(),
    );
    let bad = pay_as(&firm, &second, 2, 0).await;
    let after_bad = pay_as(&firm, &second, 3, 1).await;
    let good = [pay(&firm, 1, 0).await, pay(&firm, 1, 1).await];

    run_dry(&worker(&firm, NEVER)).await;
    for id in &good {
        assert_eq!(state(&firm, id).await, is("executed"));
    }
    assert_eq!(state(&firm, &bad).await, dropped(Reason::RejectedByLedger));
    assert_eq!(
        state(&firm, &after_bad).await,
        dropped(Reason::EarlierPaymentFailed)
    );
    // The dropped ones gave their money back: nothing is set aside, and the budget of the
    // agent that behaved counts only its own.
    assert_eq!(reservations(&firm).await, [0, 2, 2, 0]);
    assert_eq!(used(&firm).await, cc(2));
    assert_eq!(balance(&firm).await, cc(998));
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn drn_04_payments_that_cant_execute_any_more_are_dropped_before_anything_is_sent(
    pool: PgPool,
) {
    let firm = Firm::new(&pool).await;
    let worker = worker(&firm, NEVER);

    // The first expires too soon; the second signs a nonce the ledger will never reach.
    let mut soon = firm.payment("1", 0, "expires soon");
    soon.expiry_micros = common::in_minutes(1) + 1_500_000;
    let soon = firm.sign(soon);
    let soon_id = soon.payment_id.clone();
    let admission = firm.admission(Vec::new());
    assert_eq!(admission.submit_payment(soon).await, Ok(admitted(1)));
    let after = pay(&firm, 1, 1).await;
    tokio::time::sleep(Duration::from_millis(1600)).await;
    let pass = worker.send_due().await.unwrap();
    assert_eq!((pass.done, pass.trouble), (1, None));
    assert_eq!(state(&firm, &soon_id).await, dropped(Reason::Expired));
    assert_eq!(
        state(&firm, &after).await,
        dropped(Reason::EarlierPaymentFailed)
    );

    // The agent is told the nonce is free again, and pays with it.
    let again = pay(&firm, 1, 0).await;
    // Then it is revoked, with that payment still waiting.
    let mut conn = pool.acquire().await.unwrap();
    assert!(
        agents::revoke(&mut conn, firm.world.organisation, firm.world.agent)
            .await
            .unwrap()
    );
    drop(conn);
    worker.send_due().await.unwrap();
    assert_eq!(state(&firm, &again).await, dropped(Reason::AgentRevoked));

    // So is an agent whose delegation the organisation took off the ledger itself.
    let second = firm.add_agent(8).await;
    let theirs = pay_as(&firm, &second, 1, 0).await;
    firm.rail.revoke(&second.registration_id);
    worker.send_due().await.unwrap();
    assert_eq!(state(&firm, &theirs).await, dropped(Reason::AgentRevoked));

    assert!(firm.rail.submissions().is_empty());
    assert_eq!(reservations(&firm).await, [0, 0, 4, 0]);
    assert_eq!(used(&firm).await, Amount::ZERO);
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn drn_05_a_reserved_holding_the_organisation_spent_is_replaced_or_the_payment_dropped(
    pool: PgPool,
) {
    let firm = Firm::with_holdings(&pool, &[50, 7, 6]).await;
    let worker = worker(&firm, NEVER);
    let spend_largest = async || {
        let holdings = firm
            .rail
            .holdings(&firm.sender, &[common::instrument("Amulet")])
            .await
            .unwrap();
        let largest = holdings.iter().max_by_key(|h| h.amount).unwrap();
        firm.rail.spend_elsewhere(&firm.sender, &largest.contract);
    };

    // 10 CC was set aside in the 50, which the firm then spends itself: the 7 and the 6
    // take its place.
    let id = pay(&firm, 10, 0).await;
    spend_largest().await;
    run_dry(&worker).await;
    assert_eq!(state(&firm, &id).await, is("executed"));
    assert_eq!(reservations(&firm).await, [0, 2, 0, 1]);
    assert_eq!(balance(&firm).await, cc(3));

    // This time nothing is left to take its place, for it or for the agent's next one.
    firm.fund("Amulet", 20);
    let short = pay(&firm, 15, 1).await;
    let after = pay(&firm, 2, 2).await;
    spend_largest().await;
    run_dry(&worker).await;
    assert_eq!(
        state(&firm, &short).await,
        dropped(Reason::InsufficientFunds)
    );
    assert_eq!(
        state(&firm, &after).await,
        dropped(Reason::EarlierPaymentFailed)
    );
    assert_eq!(balance(&firm).await, cc(3));
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn drn_06_a_ledger_that_is_busy_or_away_costs_a_payment_nothing(pool: PgPool) {
    let firm = Firm::new(&pool).await;
    let worker = worker(&firm, NEVER);
    let id = pay(&firm, 10, 0).await;

    // Busy: nothing committed, and it isn't the payment's fault.
    for _ in 0..12 {
        firm.rail
            .fail_next_submit(SubmitFault::Reject(RejectionKind::Busy));
        assert!(worker.send_due().await.unwrap().trouble.is_some());
        assert_eq!(state(&firm, &id).await, is("pending"));
    }
    // Away: nothing is even taken.
    firm.rail
        .fail_next_read(LedgerError::unknown(UnknownKind::ConnectionLost, "away"));
    assert!(worker.send_due().await.unwrap().trouble.is_some());
    let attempts: i32 = sqlx::query_scalar("SELECT attempts FROM intents")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(attempts, 0);
    assert_eq!(used(&firm).await, cc(10));

    run_dry(&worker).await;
    assert_eq!(state(&firm, &id).await, is("executed"));

    // Refused again and again for no reason we know: dropped in the end.
    let unlucky = pay(&firm, 10, 1).await;
    for _ in 0..10 {
        firm.rail
            .fail_next_submit(SubmitFault::Reject(RejectionKind::StaleContract));
        worker.send_due().await.unwrap();
    }
    assert_eq!(
        state(&firm, &unlucky).await,
        dropped(Reason::TooManyAttempts)
    );
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn rcn_01_a_payment_whose_answer_was_lost_is_settled_from_the_ledgers_record(pool: PgPool) {
    let firm = Firm::with_holdings(&pool, &[50, 50]).await;
    let worker = worker(&firm, NEVER);
    let id = pay(&firm, 10, 0).await;
    firm.rail
        .fail_next_submit(SubmitFault::UnknownAfterCommit(UnknownKind::Timeout));

    // The money moved, but no one was told: nothing is recorded and nothing given back.
    assert!(worker.send_due().await.unwrap().trouble.is_some());
    assert_eq!(state(&firm, &id).await, is("draining"));
    assert_eq!(reservations(&firm).await, [1, 0, 0, 0]);
    let admission = firm.admission(Vec::new());
    assert_eq!(
        status(&firm, &admission, &id).await.status,
        PaymentStatus::Pending
    );
    // Nothing more of this agent goes until it is known.
    let next = pay(&firm, 10, 1).await;
    assert_eq!(worker.send_due().await.unwrap().done, 0);

    tokio::time::sleep(Duration::from_millis(5)).await;
    assert_eq!(worker.settle_due().await.unwrap().done, 1);
    assert_eq!(state(&firm, &id).await, is("executed"));
    run_dry(&worker).await;
    assert_eq!(state(&firm, &next).await, is("executed"));
    assert_eq!(firm.rail.executed().len(), 2);
    assert_eq!(balance(&firm).await, cc(80));
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn rcn_02_a_worker_that_dies_at_any_point_leaves_no_payment_paid_twice_or_in_doubt(
    pool: PgPool,
) {
    let firm = Firm::new(&pool).await;
    let patient = worker(&firm, NEVER);
    let done_waiting = worker(&firm, Duration::ZERO);
    let mut paid = Vec::new();
    for (nonce, fault) in (0u64..).zip([
        SubmitFault::SilentBeforeCommit,
        SubmitFault::SilentAfterCommit,
        SubmitFault::SilentBeforeCommit,
    ]) {
        let id = pay(&firm, 10, nonce).await;
        let committed = fault == SubmitFault::SilentAfterCommit;
        firm.rail.fail_next_submit(fault);
        dies_sending(&firm, &patient).await;
        assert_eq!(state(&firm, &id).await, is("draining"));
        // While the dead worker's lease stands, no one touches the batch.
        assert_eq!(done_waiting.settle_due().await.unwrap().done, 0);
        leases_run_out(&pool).await;

        // If the ledger has it, it settles at once. If not, it waits as long as the
        // command could still arrive, and only then goes back.
        let settled = patient.settle_due().await.unwrap();
        assert_eq!(settled.done, usize::from(committed));
        if !committed {
            assert_eq!(state(&firm, &id).await, is("draining"));
            tokio::time::sleep(Duration::from_millis(5)).await;
            assert_eq!(done_waiting.settle_due().await.unwrap().done, 1);
            assert_eq!(state(&firm, &id).await, is("pending"));
            run_dry(&patient).await;
        }
        assert_eq!(state(&firm, &id).await, is("executed"));
        paid.push(id);
    }
    assert_eq!(firm.rail.executed().len(), paid.len());
    assert_eq!(balance(&firm).await, cc(970));
    assert_eq!(used(&firm).await, cc(30));
    assert_eq!(reservations(&firm).await, [0, 3, 0, 0]);
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn rcn_03_without_the_ledgers_record_the_nonce_decides(pool: PgPool) {
    let firm = Firm::new(&pool).await;
    let worker = worker(&firm, Duration::ZERO);
    let paid = [pay(&firm, 10, 0).await, pay(&firm, 10, 1).await];
    firm.rail
        .fail_next_submit(SubmitFault::UnknownAfterCommit(UnknownKind::Timeout));
    worker.send_due().await.unwrap();
    firm.rail.forget_completions();

    tokio::time::sleep(Duration::from_millis(5)).await;
    assert_eq!(worker.settle_due().await.unwrap().done, 1);
    for id in &paid {
        assert_eq!(state(&firm, id).await, is("executed"));
    }
    // A ledger that can't be asked settles nothing.
    let third = pay(&firm, 10, 2).await;
    firm.rail
        .fail_next_submit(SubmitFault::UnknownBeforeCommit(UnknownKind::Timeout));
    worker.send_due().await.unwrap();
    tokio::time::sleep(Duration::from_millis(5)).await;
    firm.rail
        .fail_next_read(LedgerError::unknown(UnknownKind::ConnectionLost, "away"));
    assert!(worker.settle_due().await.unwrap().trouble.is_some());
    assert_eq!(state(&firm, &third).await, is("draining"));
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn rcn_04_two_workers_send_each_payment_once(pool: PgPool) {
    let firm = Firm::new(&pool).await;
    let second = firm.add_agent(8).await;
    for nonce in 0..5 {
        pay(&firm, 1, nonce).await;
        pay_as(&firm, &second, 1, nonce).await;
    }
    let (a, b) = (worker(&firm, NEVER), worker(&firm, NEVER));
    for _ in 0..10 {
        let (first, second) = tokio::join!(a.send_due(), b.send_due());
        first.unwrap();
        second.unwrap();
    }
    assert_eq!(firm.rail.executed().len(), 10);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM intents WHERE status <> 'executed'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
    assert_eq!(used(&firm).await, cc(5));
}
