//! L1: the money repositories (budget holds, intents, reservations, decisions) against a
//! real Postgres 18.
//! Each test gets a fresh database (`#[sqlx::test]`). Start the server first:
//! `docker compose -f dev/compose.yml up -d --wait` (`dev/README.md`).

#![allow(clippy::unwrap_used, missing_docs)]

use std::time::Duration;

use lg_core::Reason;
use lg_store::budgets::{self, HoldOutcome, NewHold, Settlement};
use lg_store::decisions::{self, NewDecision, Outcome};
use lg_store::ids::{BudgetId, IntentId};
use lg_store::intents::{self, Inserted, NewIntent};
use lg_store::reservations::{self, Holding, ReservationEnd, Reserved};
use lg_testkit::db::{self, World, cc};
use sqlx::PgPool;
use sqlx::types::Uuid;

fn hold_of(world: &World, intent: IntentId, amount_cc: i128, fee_cc: i128) -> NewHold {
    NewHold {
        organisation: world.organisation,
        agent: world.agent,
        budget: world.budget,
        intent,
        amount: cc(amount_cc),
        fee: cc(fee_cc),
    }
}

/// Places a hold in its own transaction, as admission does.
async fn place(pool: &PgPool, hold: &NewHold) -> HoldOutcome {
    let mut tx = pool.begin().await.unwrap();
    let outcome = budgets::hold(&mut tx, hold).await.unwrap();
    tx.commit().await.unwrap();
    outcome
}

async fn used(pool: &PgPool, world: &World) -> lg_core::Amount {
    let mut conn = pool.acquire().await.unwrap();
    budgets::used_in_window(&mut conn, world.budget)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn hld_02_a_hold_within_its_limits_is_placed_and_one_over_any_limit_writes_nothing(
    pool: PgPool,
) {
    let world = db::world(&pool).await;
    let intent = db::intent(&pool, &world, 0, cc(50)).await;

    // 51 CC is over the 50 CC per payment; a 2 CC fee is over the 1 CC maximum.
    assert_eq!(
        place(&pool, &hold_of(&world, intent, 51, 0)).await,
        HoldOutcome::OverPaymentLimit
    );
    assert_eq!(
        place(&pool, &hold_of(&world, intent, 10, 2)).await,
        HoldOutcome::OverMaxFee
    );
    let elsewhere = NewHold {
        budget: BudgetId(Uuid::nil()),
        ..hold_of(&world, intent, 10, 0)
    };
    assert_eq!(place(&pool, &elsewhere).await, HoldOutcome::NoBudget);
    assert_eq!(used(&pool, &world).await, cc(0), "a refusal writes nothing");

    // 50 CC plus a 1 CC fee fits, and the hold covers both.
    let held = place(&pool, &hold_of(&world, intent, 50, 1)).await;
    assert!(matches!(held, HoldOutcome::Held(_)), "{held:?}");
    assert_eq!(used(&pool, &world).await, cc(51));
    assert_eq!(
        HoldOutcome::OverMaxFee.refusal_reason(),
        Some(Reason::OverMaxFee)
    );
    assert_eq!(held.refusal_reason(), None);
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn hld_03_the_24_hour_window_counts_open_and_posted_holds_not_voided_ones(pool: PgPool) {
    let world = db::world(&pool).await;

    // Ten payments of 50 CC fill the 500 CC day.
    let mut paid = Vec::new();
    for nonce in 0..10 {
        let intent = db::intent(&pool, &world, nonce, cc(50)).await;
        assert!(matches!(
            place(&pool, &hold_of(&world, intent, 50, 0)).await,
            HoldOutcome::Held(_)
        ));
        paid.push(intent);
    }
    let next = db::intent(&pool, &world, 10, cc(50)).await;
    assert_eq!(
        place(&pool, &hold_of(&world, next, 1, 0)).await,
        HoldOutcome::OverDailyLimit { used: cc(500) }
    );

    // Posting keeps a hold counted; voiding frees it. A hold is settled once.
    let mut conn = pool.acquire().await.unwrap();
    assert_eq!(
        budgets::settle_holds(&mut conn, paid[0], Settlement::Post)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        budgets::settle_holds(&mut conn, paid[1], Settlement::Void)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        budgets::settle_holds(&mut conn, paid[1], Settlement::Void)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        budgets::settle_holds(&mut conn, paid[1], Settlement::Post)
            .await
            .unwrap(),
        0
    );
    drop(conn);
    assert_eq!(used(&pool, &world).await, cc(450));

    assert!(matches!(
        place(&pool, &hold_of(&world, next, 50, 0)).await,
        HoldOutcome::Held(_)
    ));
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn hld_04_two_payments_racing_for_one_budget_cannot_both_fit(pool: PgPool) {
    let world = db::world(&pool).await;
    for nonce in 0..9 {
        let intent = db::intent(&pool, &world, nonce, cc(50)).await;
        assert!(matches!(
            place(&pool, &hold_of(&world, intent, 50, 0)).await,
            HoldOutcome::Held(_)
        ));
    }
    // 450 CC used: room for one more 50 CC payment, not two.
    let first = db::intent(&pool, &world, 9, cc(50)).await;
    let second = db::intent(&pool, &world, 10, cc(50)).await;

    let mut first_tx = pool.begin().await.unwrap();
    let held = budgets::hold(&mut first_tx, &hold_of(&world, first, 50, 0))
        .await
        .unwrap();
    assert!(matches!(held, HoldOutcome::Held(_)));

    // The second waits on the budget's row lock until the first commits.
    let racer_pool = pool.clone();
    let racer_hold = hold_of(&world, second, 50, 0);
    let racer = tokio::spawn(async move { place(&racer_pool, &racer_hold).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !racer.is_finished(),
        "the second hold must wait for the first to commit"
    );

    first_tx.commit().await.unwrap();
    assert_eq!(
        racer.await.unwrap(),
        HoldOutcome::OverDailyLimit { used: cc(500) }
    );
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn int_05_a_repeated_request_returns_the_first_intent_and_a_reused_key_is_refused(
    pool: PgPool,
) {
    let world = db::world(&pool).await;
    let fees = [(world.instrument, cc(1))];
    let request = NewIntent {
        organisation: world.organisation,
        agent: world.agent,
        rail: "canton",
        delegation: world.delegation,
        receiver: world.receiver,
        instrument: world.instrument,
        idempotency_key: "pay-invoice-42",
        nonce: 0,
        amount: cc(10),
        expiry_micros: 1_900_000_000_000_000,
        memo: "invoice 42",
        signature: &[1, 2, 3],
        fees: &fees,
    };

    let mut tx = pool.begin().await.unwrap();
    let Inserted::New(first) = intents::insert(&mut tx, &request).await.unwrap() else {
        panic!("the first request makes a new intent");
    };
    assert_eq!(
        intents::insert(&mut tx, &request).await.unwrap(),
        Inserted::Repeat(first)
    );
    let different = NewIntent {
        signature: &[9, 9, 9],
        ..request
    };
    assert_eq!(
        intents::insert(&mut tx, &different).await.unwrap(),
        Inserted::KeyReused(first)
    );
    tx.commit().await.unwrap();

    let stored: Vec<(String, String)> = sqlx::query_as(
        "SELECT i.amount::text, f.amount::text
         FROM intents i JOIN intent_fees f ON f.intent_id = i.id
         WHERE i.agent_id = $1 ORDER BY f.seq",
    )
    .bind(world.agent.0)
    .fetch_all(&pool)
    .await
    .unwrap();
    let expected = (cc(10).units().to_string(), cc(1).units().to_string());
    assert_eq!(
        stored,
        vec![expected],
        "one intent, its one fee, stored once"
    );
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn int_06_intents_move_only_from_the_state_each_step_expects(pool: PgPool) {
    let world = db::world(&pool).await;
    let a = db::intent(&pool, &world, 0, cc(10)).await;
    let b = db::intent(&pool, &world, 1, cc(10)).await;
    let mut conn = pool.acquire().await.unwrap();

    let batch = db::batch(&pool, &world).await;
    assert_eq!(
        intents::take_into_batch(&mut conn, batch, &[a, b])
            .await
            .unwrap(),
        2
    );
    assert_eq!(
        intents::take_into_batch(&mut conn, batch, &[a])
            .await
            .unwrap(),
        0,
        "already draining"
    );

    // A definite rejection: back to pending, batch cleared, one attempt counted.
    assert_eq!(
        intents::requeue_batch(&mut conn, batch, true)
            .await
            .unwrap(),
        2
    );
    let (attempts, submission): (i32, Option<Uuid>) =
        sqlx::query_as("SELECT attempts, submission_id FROM intents WHERE id = $1")
            .bind(a.0)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((attempts, submission), (1, None));

    let retry = db::batch(&pool, &world).await;
    assert_eq!(
        intents::take_into_batch(&mut conn, retry, &[a, b])
            .await
            .unwrap(),
        2
    );
    assert_eq!(
        intents::mark_executed(&mut conn, retry, &[a])
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        intents::drop_intents(&mut conn, &[a, b], "expired")
            .await
            .unwrap(),
        1,
        "only b"
    );

    let states: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT status, drop_reason FROM intents WHERE id = ANY($1) ORDER BY nonce")
            .bind(vec![a.0, b.0])
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        states,
        vec![
            ("executed".to_owned(), None),
            ("dropped".to_owned(), Some("expired".to_owned()))
        ]
    );
}

fn holding(cid: &str, amount_cc: i128) -> Holding {
    Holding {
        cid: cid.to_owned(),
        amount: cc(amount_cc),
    }
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn rsv_02_a_reservation_takes_every_holding_or_none_and_the_transaction_carries_on(
    pool: PgPool,
) {
    let world = db::world(&pool).await;
    let first = db::intent(&pool, &world, 0, cc(10)).await;
    let second = db::intent(&pool, &world, 1, cc(10)).await;
    let (org, cc_id) = (world.organisation, world.instrument);

    let mut tx = pool.begin().await.unwrap();
    let taken = [holding("h1", 5), holding("h2", 7)];
    assert_eq!(
        reservations::reserve(&mut tx, org, first, cc_id, &taken)
            .await
            .unwrap(),
        Reserved::Done
    );
    // h2 is taken, so nothing of this list is written, h3 included...
    let clash = [holding("h3", 5), holding("h2", 7)];
    assert_eq!(
        reservations::reserve(&mut tx, org, second, cc_id, &clash)
            .await
            .unwrap(),
        Reserved::Taken
    );
    // ...and the caller's transaction carries on.
    let free = [holding("h3", 5)];
    assert_eq!(
        reservations::reserve(&mut tx, org, second, cc_id, &free)
            .await
            .unwrap(),
        Reserved::Done
    );
    tx.commit().await.unwrap();

    let mut conn = pool.acquire().await.unwrap();
    let asked: Vec<String> = ["h1", "h2", "h3", "h4"].map(str::to_owned).to_vec();
    assert_eq!(
        reservations::blocked(&mut conn, &asked).await.unwrap(),
        vec!["h1", "h2", "h3"]
    );
    assert_eq!(
        reservations::held_for(&mut conn, second).await.unwrap(),
        vec![(world.instrument, holding("h3", 5))]
    );
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn rsv_03_released_holdings_free_up_consumed_ones_never_and_a_replacement_is_atomic(
    pool: PgPool,
) {
    let world = db::world(&pool).await;
    let a = db::intent(&pool, &world, 0, cc(10)).await;
    let b = db::intent(&pool, &world, 1, cc(10)).await;
    let (org, cc_id) = (world.organisation, world.instrument);

    let mut tx = pool.begin().await.unwrap();
    let both = [holding("h1", 5), holding("h2", 7)];
    assert_eq!(
        reservations::reserve(&mut tx, org, a, cc_id, &both)
            .await
            .unwrap(),
        Reserved::Done
    );
    // The ledger no longer has h1: swap it for h3.
    assert_eq!(
        reservations::replace(&mut tx, "h1", &holding("h3", 4))
            .await
            .unwrap(),
        Reserved::Done
    );
    // Swapping h2 for a holding b already has changes nothing.
    let b_has = [holding("h4", 9)];
    assert_eq!(
        reservations::reserve(&mut tx, org, b, cc_id, &b_has)
            .await
            .unwrap(),
        Reserved::Done
    );
    assert_eq!(
        reservations::replace(&mut tx, "h2", &holding("h4", 9))
            .await
            .unwrap(),
        Reserved::Taken
    );
    // Replacing a holding that isn't reserved is a bug, never a silent no-op.
    let missing = reservations::replace(&mut tx, "h1", &holding("h9", 1)).await;
    assert!(
        matches!(missing, Err(lg_store::StoreError::Other(_))),
        "{missing:?}"
    );
    tx.commit().await.unwrap();

    let mut conn = pool.acquire().await.unwrap();
    assert_eq!(
        reservations::held_for(&mut conn, a).await.unwrap(),
        vec![(cc_id, holding("h2", 7)), (cc_id, holding("h3", 4))]
    );

    // a is dropped: its holdings are free again, and b can take one.
    assert_eq!(
        reservations::settle(&mut conn, a, ReservationEnd::Released)
            .await
            .unwrap(),
        2
    );
    drop(conn);
    let mut tx = pool.begin().await.unwrap();
    let again = [holding("h2", 7)];
    assert_eq!(
        reservations::reserve(&mut tx, org, b, cc_id, &again)
            .await
            .unwrap(),
        Reserved::Done
    );
    tx.commit().await.unwrap();

    // b executes: its holdings are spent, and never reservable again.
    let mut conn = pool.acquire().await.unwrap();
    assert_eq!(
        reservations::settle(&mut conn, b, ReservationEnd::Consumed)
            .await
            .unwrap(),
        2
    );
    drop(conn);
    let mut tx = pool.begin().await.unwrap();
    let spent = [holding("h4", 9)];
    assert_eq!(
        reservations::reserve(&mut tx, org, a, cc_id, &spent)
            .await
            .unwrap(),
        Reserved::Taken
    );
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn dec_02_a_decision_is_recorded_once_per_payment_id_and_a_payment_is_found_by_it(
    pool: PgPool,
) {
    let world = db::world(&pool).await;
    let admitted = db::intent(&pool, &world, 0, cc(12)).await;

    let refused = NewDecision {
        organisation: world.organisation,
        agent: world.agent,
        idempotency_key: "pay_refused",
        rail: Some("canton"),
        outcome: Outcome::Refused(Reason::OverDailyLimit),
        request_json: r#"{"receiver": "vendor_a", "amount": "600"}"#,
        model: Some("llama3.1"),
    };
    let accepted = NewDecision {
        idempotency_key: "pay_admitted",
        outcome: Outcome::Admitted(admitted),
        ..refused
    };
    let mut tx = pool.begin().await.unwrap();
    assert!(decisions::record(&mut tx, &refused).await.unwrap());
    assert!(
        !decisions::record(&mut tx, &refused).await.unwrap(),
        "the first decision stands"
    );
    assert!(decisions::record(&mut tx, &accepted).await.unwrap());
    tx.commit().await.unwrap();

    let mut conn = pool.acquire().await.unwrap();
    let no = decisions::find_payment(&mut conn, world.agent, "pay_refused")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (no.refused, no.intent_status),
        (Some(Reason::OverDailyLimit), None)
    );

    let yes = decisions::find_payment(&mut conn, world.agent, "pay_admitted")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(yes.refused, None);
    assert_eq!(yes.intent_status.as_deref(), Some("pending"));
    assert_eq!(
        (yes.amount, yes.memo.as_deref()),
        (Some(cc(12)), Some("test payment"))
    );
    assert!(yes.receiver.unwrap().starts_with("vendor::"));

    assert_eq!(
        decisions::find_payment(&mut conn, world.agent, "pay_unknown")
            .await
            .unwrap(),
        None
    );
}
