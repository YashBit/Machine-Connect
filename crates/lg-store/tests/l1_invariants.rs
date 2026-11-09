//! L1: the database's own rules, tested against a real Postgres 18 (BUILD_README §4).
//!
//! Each test gets a fresh database with every migration applied: `#[sqlx::test]`
//! creates it on the server in `DATABASE_URL`, runs the test, and drops it. A test then
//! tries to break one rule with plain SQL, as a bug or a careless migration would, and
//! checks that Postgres refuses it by the rule's name, as the engine sees it through
//! [`StoreError`]. Where a rule also allows something (a dropped intent's nonce can be
//! signed again), the test checks that too.
//!
//! Constraints the migration doesn't name have Postgres's names: `<table>_<column>_check`
//! for a column's CHECK, `<table>_<columns>_fkey` for a foreign key (all under its
//! 63-byte limit, so never cut).
//!
//! `hld_05` is a property test: proptest draws random holds, posts and voids, and the
//! database must agree with a simple model of the rolling day.
//!
//! Start the database first: `docker compose -f dev/compose.yml up -d --wait`
//! (`dev/README.md`).

#![allow(clippy::unwrap_used, missing_docs)]

use lg_store::budgets::{self, HoldOutcome, NewHold, Settlement};
use lg_store::ids::IntentId;
use lg_store::{Rule, StoreError};
use lg_testkit::db::{self, DAILY_CC, World, cc};
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;
use sqlx::PgPool;
use sqlx::types::Uuid;

/// Every table the migrations create, in byte order.
const TABLES: [&str; 23] = [
    "agents",
    "api_keys",
    "budget_holds",
    "budget_settlements",
    "budgets",
    "decisions",
    "delegations",
    "instruments",
    "intent_fees",
    "intents",
    "jobs",
    "memberships",
    "organisations",
    "rail_accounts",
    "rail_cursors",
    "rails",
    "receivers",
    "relayers",
    "request_nonces",
    "reservations",
    "signing_requests",
    "submissions",
    "transaction_log",
];

/// Runs one statement. A refusal comes back as the engine would see it.
async fn run(pool: &PgPool, sql: &str) -> Result<u64, StoreError> {
    sqlx::query(sql)
        .execute(pool)
        .await
        .map(|done| done.rows_affected())
        .map_err(StoreError::from)
}

/// Runs a statement that must work.
async fn must(pool: &PgPool, sql: &str) {
    if let Err(error) = run(pool, sql).await {
        panic!("{sql}\nwas refused: {error}");
    }
}

/// Inserts a row that must work, and returns its id.
async fn insert(pool: &PgPool, sql: &str) -> Uuid {
    match sqlx::query_scalar(sql).fetch_one(pool).await {
        Ok(id) => id,
        Err(error) => panic!("{sql}\nwas refused: {error}"),
    }
}

/// The statement was refused by `rule`, under the constraint `name`.
#[track_caller]
fn refused(result: Result<u64, StoreError>, rule: Rule, name: &str) {
    match result {
        Err(StoreError::Refused {
            rule: got,
            constraint: Some(constraint),
            ..
        }) if got == rule && constraint == name => {}
        other => panic!("expected a refusal ({rule}) by {name}, got {other:?}"),
    }
}

/// An intent as plain SQL, built from a world's rows. A test changes the field its rule
/// is about.
#[derive(Debug, Clone)]
struct IntentRow {
    organisation: Uuid,
    agent: Uuid,
    rail: &'static str,
    delegation: Uuid,
    receiver: Uuid,
    instrument: Uuid,
    key: String,
    nonce: i64,
    amount: &'static str,
    memo: String,
    status: &'static str,
}

impl IntentRow {
    fn of(world: &World, nonce: i64) -> Self {
        Self {
            organisation: world.organisation.0,
            agent: world.agent.0,
            rail: "canton",
            delegation: world.delegation.0,
            receiver: world.receiver.0,
            instrument: world.instrument.0,
            key: format!("key-{nonce}"),
            nonce,
            amount: "10",
            memo: "invoice".to_owned(),
            status: "pending",
        }
    }

    fn sql(&self) -> String {
        format!(
            "INSERT INTO intents (organisation_id, agent_id, rail, delegation_id, receiver_id,
                                  instrument_id, idempotency_key, nonce, amount, expiry_micros,
                                  memo, signature, status)
             VALUES ('{}', '{}', '{}', '{}', '{}', '{}', '{}', {}, {}, 1, '{}', '\\x01', '{}')
             RETURNING id",
            self.organisation,
            self.agent,
            self.rail,
            self.delegation,
            self.receiver,
            self.instrument,
            self.key,
            self.nonce,
            self.amount,
            self.memo,
            self.status,
        )
    }
}

/// USDC on Arc, shared like the worlds' CC.
async fn usdc(pool: &PgPool) -> Uuid {
    insert(
        pool,
        "INSERT INTO instruments (rail, symbol, ledger_id, decimals)
         VALUES ('arc', 'USDC', '0x3600000000000000000000000000000000000000', 6)
         ON CONFLICT ON CONSTRAINT instruments_ledger_ref DO UPDATE SET decimals = 6
         RETURNING id",
    )
    .await
}

/// A second agent in the world's organisation, with no delegation or budget.
async fn second_agent(pool: &PgPool, world: &World) -> Uuid {
    let org = world.organisation.0;
    insert(
        pool,
        &format!(
            "INSERT INTO agents (organisation_id, name) VALUES ('{org}', 'second-llm') RETURNING id"
        ),
    )
    .await
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn mig_01_the_baseline_applies_and_creates_every_table(pool: PgPool) -> sqlx::Result<()> {
    // sqlx's own bookkeeping table starts with an underscore; ours never do.
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables \
         WHERE table_schema = 'public' AND table_type = 'BASE TABLE' \
           AND left(table_name, 1) <> '_' \
         ORDER BY table_name::text COLLATE \"C\"",
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(tables, TABLES);

    let applied: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE success ORDER BY version")
            .fetch_all(&pool)
            .await?;
    assert_eq!(applied.first(), Some(&1), "the baseline is version 1");
    Ok(())
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn own_01_no_row_points_at_another_organisations_rows(pool: PgPool) {
    let ours = db::world(&pool).await;
    let theirs = db::world(&pool).await;
    let (org, agent, budget) = (ours.organisation.0, ours.agent.0, ours.budget.0);
    let their_agent = theirs.agent.0;
    let usdc = usdc(&pool).await;

    // An intent under their delegation, to their receiver, or into their batch.
    let row = IntentRow {
        delegation: theirs.delegation.0,
        ..IntentRow::of(&ours, 0)
    };
    refused(
        run(&pool, &row.sql()).await,
        Rule::Unmatched,
        "intents_organisation_id_agent_id_rail_delegation_id_fkey",
    );
    let row = IntentRow {
        receiver: theirs.receiver.0,
        ..IntentRow::of(&ours, 0)
    };
    refused(
        run(&pool, &row.sql()).await,
        Rule::Unmatched,
        "intents_organisation_id_rail_receiver_id_fkey",
    );
    let intent = db::intent(&pool, &ours, 0, cc(10)).await.0;
    let their_batch = db::batch(&pool, &theirs).await.0;
    let sql = format!(
        "UPDATE intents SET status = 'draining', submission_id = '{their_batch}' WHERE id = '{intent}'"
    );
    refused(
        run(&pool, &sql).await,
        Rule::Unmatched,
        "intents_organisation_id_rail_submission_id_fkey",
    );

    // A delegation on their rail account.
    let second = second_agent(&pool, &ours).await;
    let their_account = theirs.rail_account.0;
    let sql = format!(
        "INSERT INTO delegations (organisation_id, agent_id, rail, rail_account_id,
                                  registration_id, provider, agent_key)
         VALUES ('{org}', '{second}', 'canton', '{their_account}', 'reg-x', 'c8', 'key')"
    );
    refused(
        run(&pool, &sql).await,
        Rule::Unmatched,
        "delegations_organisation_id_rail_rail_account_id_fkey",
    );

    // A budget, or a request nonce, for their agent.
    let sql = format!(
        "INSERT INTO budgets (organisation_id, agent_id, instrument_id,
                              per_payment_limit, daily_limit, max_fee)
         VALUES ('{org}', '{their_agent}', '{usdc}', 1, 1, 0)"
    );
    refused(
        run(&pool, &sql).await,
        Rule::Unmatched,
        "budgets_organisation_id_agent_id_fkey",
    );
    let sql = format!(
        "INSERT INTO request_nonces (organisation_id, agent_id, nonce, expires_at)
         VALUES ('{org}', '{their_agent}', 'n-1', now() + interval '5 minutes')"
    );
    refused(
        run(&pool, &sql).await,
        Rule::Unmatched,
        "request_nonces_organisation_id_agent_id_fkey",
    );

    // A hold on their budget; a reservation or a decision for their intent.
    let their_budget = theirs.budget.0;
    let sql = format!(
        "INSERT INTO budget_holds (organisation_id, agent_id, budget_id, intent_id, amount)
         VALUES ('{org}', '{agent}', '{their_budget}', '{intent}', 1)"
    );
    refused(
        run(&pool, &sql).await,
        Rule::Unmatched,
        "budget_holds_organisation_id_agent_id_budget_id_fkey",
    );
    let their_intent = db::intent(&pool, &theirs, 0, cc(10)).await.0;
    let cc_id = ours.instrument.0;
    let sql = format!(
        "INSERT INTO reservations (organisation_id, intent_id, instrument_id, holding_cid, amount)
         VALUES ('{org}', '{their_intent}', '{cc_id}', 'h1', 5)"
    );
    refused(
        run(&pool, &sql).await,
        Rule::Unmatched,
        "reservations_organisation_id_rail_intent_id_fkey",
    );
    let sql = format!(
        "INSERT INTO decisions (organisation_id, agent_id, idempotency_key, intent_id, rail,
                                outcome, request)
         VALUES ('{org}', '{agent}', 'pay_x', '{their_intent}', 'canton', 'admitted', '{{}}')"
    );
    refused(
        run(&pool, &sql).await,
        Rule::Unmatched,
        "decisions_organisation_id_agent_id_intent_id_fkey",
    );

    // Our own rows work, so it was the other organisation that was refused.
    let sql = format!(
        "INSERT INTO budget_holds (organisation_id, agent_id, budget_id, intent_id, amount)
         VALUES ('{org}', '{agent}', '{budget}', '{intent}', 1)"
    );
    must(&pool, &sql).await;
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn ral_01_a_rail_is_a_known_one_and_an_intents_rail_matches_its_receiver_instrument_and_delegation(
    pool: PgPool,
) {
    let world = db::world(&pool).await;
    let (org, agent) = (world.organisation.0, world.agent.0);

    let sql = format!(
        "INSERT INTO receivers (organisation_id, rail, address, label)
         VALUES ('{org}', 'solana', 'addr', 'Vendor S')"
    );
    refused(
        run(&pool, &sql).await,
        Rule::Unmatched,
        "receivers_rail_fkey",
    );
    refused(
        run(
            &pool,
            "INSERT INTO instruments (rail, symbol, ledger_id, decimals)
             VALUES ('solana', 'SOL', 'So111', 9)",
        )
        .await,
        Rule::Unmatched,
        "instruments_rail_fkey",
    );

    // The same organisation and agent on Arc: an account, a delegation, a receiver.
    let account = insert(
        &pool,
        &format!(
            "INSERT INTO rail_accounts (organisation_id, rail, ledger_ref)
             VALUES ('{org}', 'arc', '0xorg') RETURNING id"
        ),
    )
    .await;
    let delegation = insert(
        &pool,
        &format!(
            "INSERT INTO delegations (organisation_id, agent_id, rail, rail_account_id,
                                      registration_id, provider, agent_key)
             VALUES ('{org}', '{agent}', 'arc', '{account}', 'reg-arc', '0xrelayer', '0xagent')
             RETURNING id"
        ),
    )
    .await;
    let receiver = insert(
        &pool,
        &format!(
            "INSERT INTO receivers (organisation_id, rail, address, label)
             VALUES ('{org}', 'arc', '0xvendor', 'Vendor A on Arc') RETURNING id"
        ),
    )
    .await;
    let usdc = usdc(&pool).await;

    // A Canton intent can't use any one of them.
    let to_arc = IntentRow {
        receiver,
        ..IntentRow::of(&world, 0)
    };
    refused(
        run(&pool, &to_arc.sql()).await,
        Rule::Unmatched,
        "intents_organisation_id_rail_receiver_id_fkey",
    );
    let in_usdc = IntentRow {
        instrument: usdc,
        ..IntentRow::of(&world, 0)
    };
    refused(
        run(&pool, &in_usdc.sql()).await,
        Rule::Unmatched,
        "intents_instrument_id_rail_fkey",
    );
    let under_arc = IntentRow {
        delegation,
        ..IntentRow::of(&world, 0)
    };
    refused(
        run(&pool, &under_arc.sql()).await,
        Rule::Unmatched,
        "intents_organisation_id_agent_id_rail_delegation_id_fkey",
    );

    // An Arc intent with all three on Arc is fine.
    let on_arc = IntentRow {
        rail: "arc",
        delegation,
        receiver,
        instrument: usdc,
        ..IntentRow::of(&world, 0)
    };
    insert(&pool, &on_arc.sql()).await;
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn ral_02_one_live_rail_account_per_organisation_per_rail_and_a_ledger_account_has_one_owner(
    pool: PgPool,
) {
    let ours = db::world(&pool).await;
    let theirs = db::world(&pool).await;
    let org = ours.organisation.0;

    let sql = format!(
        "INSERT INTO rail_accounts (organisation_id, rail, ledger_ref)
         VALUES ('{org}', 'canton', 'org::second')"
    );
    refused(
        run(&pool, &sql).await,
        Rule::Taken,
        "rail_accounts_one_per_rail",
    );

    // A new organisation can't claim their party.
    let newcomer = insert(
        &pool,
        "INSERT INTO organisations (name) VALUES ('Newcomer') RETURNING id",
    )
    .await;
    let their_party: String =
        sqlx::query_scalar("SELECT ledger_ref FROM rail_accounts WHERE id = $1")
            .bind(theirs.rail_account.0)
            .fetch_one(&pool)
            .await
            .unwrap();
    let sql = format!(
        "INSERT INTO rail_accounts (organisation_id, rail, ledger_ref)
         VALUES ('{newcomer}', 'canton', '{their_party}')"
    );
    refused(
        run(&pool, &sql).await,
        Rule::Taken,
        "rail_accounts_ledger_ref",
    );

    // A failed account can be retried; a pending one can't be doubled.
    let account = |ledger_ref: &str| {
        format!(
            "INSERT INTO rail_accounts (organisation_id, rail, ledger_ref)
             VALUES ('{newcomer}', 'arc', '{ledger_ref}') RETURNING id"
        )
    };
    let first = insert(&pool, &account("0xfirst")).await;
    refused(
        run(&pool, &account("0xsecond")).await,
        Rule::Taken,
        "rail_accounts_one_per_rail",
    );
    must(
        &pool,
        &format!("UPDATE rail_accounts SET status = 'failed' WHERE id = '{first}'"),
    )
    .await;
    insert(&pool, &account("0xsecond")).await;
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn ins_01_an_instruments_decimals_admin_and_id_follow_its_rail_and_it_is_listed_once(
    pool: PgPool,
) {
    db::world(&pool).await; // CC: canton, DSO::1220dso, Amulet
    let instrument = |rail: &str, admin: &str, id: &str, decimals: i32| {
        format!(
            "INSERT INTO instruments (rail, symbol, admin, ledger_id, decimals)
             VALUES ('{rail}', 'TKN', {admin}, '{id}', {decimals})"
        )
    };
    let cases = [
        (
            instrument("arc", "NULL", "0xtoken", 19),
            "instruments_decimals_check",
        ),
        (
            instrument("canton", "'DSO::1'", "Token", 11),
            "instruments_canton_decimals",
        ),
        (
            instrument("canton", "NULL", "Token", 6),
            "instruments_admin_per_rail",
        ),
        (
            instrument("arc", "'DSO::1'", "0xtoken", 6),
            "instruments_admin_per_rail",
        ),
        (
            instrument("canton", "'DSO::1'", "Tok:en", 6),
            "instruments_canton_id",
        ),
        (
            instrument("canton", "'DSO::1'", "Tok,en", 6),
            "instruments_canton_id",
        ),
    ];
    for (sql, name) in &cases {
        refused(run(&pool, sql).await, Rule::Invalid, name);
    }

    refused(
        run(&pool, &instrument("canton", "'DSO::1220dso'", "Amulet", 10)).await,
        Rule::Taken,
        "instruments_ledger_ref",
    );
    // 18 decimals is fine on Arc, and a missing admin counts as equal: listed once.
    must(&pool, &instrument("arc", "NULL", "0xtoken", 18)).await;
    refused(
        run(&pool, &instrument("arc", "NULL", "0xtoken", 6)).await,
        Rule::Taken,
        "instruments_ledger_ref",
    );
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn agt_01_one_live_delegation_per_agent_per_rail_a_registration_id_once_and_an_intents_delegation_is_its_agents(
    pool: PgPool,
) {
    let world = db::world(&pool).await;
    let (org, agent, account) = (world.organisation.0, world.agent.0, world.rail_account.0);
    let used: String = sqlx::query_scalar("SELECT registration_id FROM delegations WHERE id = $1")
        .bind(world.delegation.0)
        .fetch_one(&pool)
        .await
        .unwrap();
    let delegation = |agent: Uuid, registration: &str| {
        format!(
            "INSERT INTO delegations (organisation_id, agent_id, rail, rail_account_id,
                                      registration_id, provider, agent_key)
             VALUES ('{org}', '{agent}', 'canton', '{account}', '{registration}',
                     'c8-validator::1220c8', 'key')
             RETURNING id"
        )
    };

    refused(
        run(&pool, &delegation(agent, "reg-new")).await,
        Rule::Taken,
        "delegations_one_live_per_rail",
    );
    let second = second_agent(&pool, &world).await;
    refused(
        run(&pool, &delegation(second, &used)).await,
        Rule::Taken,
        "delegations_registration",
    );
    let row = IntentRow {
        agent: second,
        ..IntentRow::of(&world, 0)
    };
    refused(
        run(&pool, &row.sql()).await,
        Rule::Unmatched,
        "intents_organisation_id_agent_id_rail_delegation_id_fkey",
    );

    // Once the first is archived, the agent can be granted again.
    let first = world.delegation.0;
    must(
        &pool,
        &format!("UPDATE delegations SET status = 'archived' WHERE id = '{first}'"),
    )
    .await;
    insert(&pool, &delegation(agent, "reg-new")).await;
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn bud_01_one_budget_per_agent_per_instrument_with_limits_above_zero_and_the_payment_within_the_day(
    pool: PgPool,
) {
    let world = db::world(&pool).await;
    let (org, cc_id) = (world.organisation.0, world.instrument.0);
    let second = second_agent(&pool, &world).await;
    let budget = |agent: Uuid, per_payment: i64, daily: i64, max_fee: i64| {
        format!(
            "INSERT INTO budgets (organisation_id, agent_id, instrument_id,
                                  per_payment_limit, daily_limit, max_fee)
             VALUES ('{org}', '{agent}', '{cc_id}', {per_payment}, {daily}, {max_fee})"
        )
    };

    refused(
        run(&pool, &budget(world.agent.0, 10, 100, 0)).await,
        Rule::Taken,
        "budgets_one_per_instrument",
    );
    // A daily limit above zero follows from these two: the payment limit is above zero
    // and within the daily limit.
    refused(
        run(&pool, &budget(second, 0, 100, 0)).await,
        Rule::Invalid,
        "budgets_per_payment_limit_check",
    );
    refused(
        run(&pool, &budget(second, 200, 100, 0)).await,
        Rule::Invalid,
        "budgets_per_payment_within_daily",
    );
    refused(
        run(&pool, &budget(second, 10, 100, -1)).await,
        Rule::Invalid,
        "budgets_max_fee_check",
    );
    must(&pool, &budget(second, 100, 100, 0)).await;
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn int_01_one_agent_cannot_store_two_intents_under_one_idempotency_key(pool: PgPool) {
    let ours = db::world(&pool).await;
    let theirs = db::world(&pool).await;
    let under = |world: &World, nonce: i64| {
        IntentRow {
            key: "pay_1".to_owned(),
            ..IntentRow::of(world, nonce)
        }
        .sql()
    };

    insert(&pool, &under(&ours, 0)).await;
    refused(
        run(&pool, &under(&ours, 1)).await,
        Rule::Taken,
        "intents_idempotency_key",
    );
    insert(&pool, &under(&theirs, 0)).await; // another agent's keys are its own
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn int_02_two_live_intents_cannot_share_a_nonce_until_one_is_executed_or_dropped(
    pool: PgPool,
) {
    let world = db::world(&pool).await;
    let at_five = |key: &str| {
        IntentRow {
            key: key.to_owned(),
            ..IntentRow::of(&world, 5)
        }
        .sql()
    };

    let first = insert(&pool, &at_five("first")).await;
    refused(
        run(&pool, &at_five("second")).await,
        Rule::Taken,
        "intents_live_nonce",
    );
    must(
        &pool,
        &format!(
            "UPDATE intents SET status = 'dropped', drop_reason = 'expired', settled_at = now()
             WHERE id = '{first}'"
        ),
    )
    .await;

    let second = insert(&pool, &at_five("second")).await;
    let batch = db::batch(&pool, &world).await.0;
    must(
        &pool,
        &format!(
            "UPDATE intents SET status = 'draining', submission_id = '{batch}' WHERE id = '{second}'"
        ),
    )
    .await;
    refused(
        run(&pool, &at_five("third")).await,
        Rule::Taken,
        "intents_live_nonce",
    );
    must(
        &pool,
        &format!(
            "UPDATE intents SET status = 'executed', settled_at = now() WHERE id = '{second}'"
        ),
    )
    .await;
    insert(&pool, &at_five("third")).await;
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn int_03_an_intents_signed_fields_never_change_and_its_amount_and_memo_are_in_range(
    pool: PgPool,
) {
    let world = db::world(&pool).await;
    let intent = db::intent(&pool, &world, 0, cc(10)).await.0;

    for change in [
        "amount = amount + 1",
        "memo = 'changed'",
        "nonce = nonce + 1",
        "signature = '\\x02'",
        "expiry_micros = 2",
        "idempotency_key = 'other'",
        "receiver_id = receiver_id",
    ] {
        let sql = format!("UPDATE intents SET {change} WHERE id = '{intent}'");
        refused(
            run(&pool, &sql).await,
            Rule::Immutable,
            "intents_signed_fields",
        );
    }
    // What isn't signed can change.
    must(
        &pool,
        &format!("UPDATE intents SET attempts = attempts + 1 WHERE id = '{intent}'"),
    )
    .await;

    let zero = IntentRow {
        amount: "0",
        ..IntentRow::of(&world, 1)
    };
    refused(
        run(&pool, &zero.sql()).await,
        Rule::Invalid,
        "intents_amount_check",
    );
    for memo in [String::new(), "m".repeat(1025)] {
        let row = IntentRow {
            memo,
            ..IntentRow::of(&world, 1)
        };
        refused(
            run(&pool, &row.sql()).await,
            Rule::Invalid,
            "intents_memo_check",
        );
    }
    let longest = IntentRow {
        memo: "m".repeat(1024),
        ..IntentRow::of(&world, 1)
    };
    insert(&pool, &longest.sql()).await;
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn int_04_an_intents_batch_drop_reason_and_settled_time_follow_its_status(pool: PgPool) {
    let world = db::world(&pool).await;
    let intent = db::intent(&pool, &world, 0, cc(10)).await.0;
    let batch = db::batch(&pool, &world).await.0;
    let set = |change: &str| format!("UPDATE intents SET {change} WHERE id = '{intent}'");

    let cases = [
        // A pending intent names no batch, has no reason and hasn't settled.
        (set(&format!("submission_id = '{batch}'")), "intents_batch"),
        (set("drop_reason = 'expired'"), "intents_drop_reason"),
        (set("settled_at = now()"), "intents_settled_at"),
        // A draining one names its batch; a dropped one says why.
        (set("status = 'draining'"), "intents_batch"),
        (
            set("status = 'dropped', settled_at = now()"),
            "intents_drop_reason",
        ),
    ];
    for (sql, name) in &cases {
        refused(run(&pool, sql).await, Rule::Invalid, name);
    }

    must(
        &pool,
        &set(&format!("status = 'draining', submission_id = '{batch}'")),
    )
    .await;
    // An executed one has settled.
    refused(
        run(&pool, &set("status = 'executed'")).await,
        Rule::Invalid,
        "intents_settled_at",
    );
    must(&pool, &set("status = 'executed', settled_at = now()")).await;
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn fee_01_an_intent_signs_at_most_16_fees_one_per_instrument_above_zero_on_its_rail_never_changed(
    pool: PgPool,
) {
    let world = db::world(&pool).await;
    let (org, cc_id) = (world.organisation.0, world.instrument.0);
    let intent = db::intent(&pool, &world, 0, cc(10)).await.0;
    let usdc = usdc(&pool).await;
    let other = insert(
        &pool,
        "INSERT INTO instruments (rail, symbol, admin, ledger_id, decimals)
         VALUES ('canton', 'XYZ', 'DSO::1220dso', 'Other', 10) RETURNING id",
    )
    .await;
    let fee = |seq: i32, rail: &str, instrument: Uuid, amount: i64| {
        format!(
            "INSERT INTO intent_fees (intent_id, organisation_id, rail, seq, instrument_id, amount)
             VALUES ('{intent}', '{org}', '{rail}', {seq}, '{instrument}', {amount})"
        )
    };

    must(&pool, &fee(0, "canton", cc_id, 1)).await;
    // Positions 0 to 15, each once: at most 16 fees.
    refused(
        run(&pool, &fee(16, "canton", other, 1)).await,
        Rule::Invalid,
        "intent_fees_seq_check",
    );
    refused(
        run(&pool, &fee(0, "canton", other, 1)).await,
        Rule::Taken,
        "intent_fees_order",
    );
    refused(
        run(&pool, &fee(1, "canton", cc_id, 1)).await,
        Rule::Taken,
        "intent_fees_one_per_instrument",
    );
    refused(
        run(&pool, &fee(1, "canton", other, 0)).await,
        Rule::Invalid,
        "intent_fees_amount_check",
    );
    refused(
        run(&pool, &fee(1, "arc", usdc, 1)).await,
        Rule::Unmatched,
        "intent_fees_organisation_id_rail_intent_id_fkey",
    );
    refused(
        run(&pool, &fee(1, "canton", usdc, 1)).await,
        Rule::Unmatched,
        "intent_fees_instrument_id_rail_fkey",
    );
    must(&pool, &fee(1, "canton", other, 1)).await;

    for sql in [
        "UPDATE intent_fees SET amount = 2",
        "DELETE FROM intent_fees",
    ] {
        refused(
            run(&pool, sql).await,
            Rule::Immutable,
            "intent_fees_append_only",
        );
    }
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn stm_01_every_status_starts_where_its_machine_starts_and_moves_only_along_it(pool: PgPool) {
    let world = db::world(&pool).await;
    let (org, cc_id) = (world.organisation.0, world.instrument.0);
    let intent = db::intent(&pool, &world, 0, cc(10)).await.0;
    let batch = db::batch(&pool, &world).await.0;
    let job = insert(
        &pool,
        &format!(
            "INSERT INTO jobs (organisation_id, kind, request_hash, payload)
             VALUES ('{org}', 'allocate_party', decode(repeat('ab', 32), 'hex'), '{{}}')
             RETURNING id"
        ),
    )
    .await;
    let reservation = insert(
        &pool,
        &format!(
            "INSERT INTO reservations (organisation_id, intent_id, instrument_id, holding_cid, amount)
             VALUES ('{org}', '{intent}', '{cc_id}', 'h1', 5) RETURNING id"
        ),
    )
    .await;
    must(
        &pool,
        &format!(
            "UPDATE reservations SET status = 'consumed', settled_at = now() WHERE id = '{reservation}'"
        ),
    )
    .await;
    let executed = IntentRow {
        status: "executed",
        ..IntentRow::of(&world, 1)
    };

    // A row can't start past its machine's first state...
    let starts = [
        (
            "agents",
            format!(
                "INSERT INTO agents (organisation_id, name, status) VALUES ('{org}', 'x', 'active')"
            ),
        ),
        (
            "rail_accounts",
            format!(
                "INSERT INTO rail_accounts (organisation_id, rail, ledger_ref, status)
                 VALUES ('{org}', 'arc', '0xorg', 'active')"
            ),
        ),
        (
            "delegations",
            format!(
                "INSERT INTO delegations (organisation_id, agent_id, rail, rail_account_id,
                                          registration_id, provider, agent_key, status)
                 VALUES ('{org}', '{}', 'canton', '{}', 'reg-x', 'c8', 'key', 'active')",
                world.agent.0, world.rail_account.0
            ),
        ),
        (
            "submissions",
            format!(
                "INSERT INTO submissions (organisation_id, rail, kind, status, offset_lower_bound)
                 VALUES ('{org}', 'canton', 'drain', 'submitted', 0)"
            ),
        ),
        ("intents", executed.sql()),
        (
            "reservations",
            format!(
                "INSERT INTO reservations (organisation_id, intent_id, instrument_id, holding_cid,
                                           amount, status)
                 VALUES ('{org}', '{intent}', '{cc_id}', 'h2', 5, 'consumed')"
            ),
        ),
        (
            "jobs",
            format!(
                "INSERT INTO jobs (organisation_id, kind, request_hash, payload, status)
                 VALUES ('{org}', 'allocate_party', decode(repeat('cd', 32), 'hex'), '{{}}',
                         'completed')"
            ),
        ),
    ];
    // ...or move anywhere its machine doesn't go.
    let moves = [
        ("agents", world.agent.0, "pending"),
        ("rail_accounts", world.rail_account.0, "pending"),
        ("delegations", world.delegation.0, "prepared"),
        ("submissions", batch, "prepare_allowed"),
        ("intents", intent, "executed"),
        ("reservations", reservation, "reserved"),
        ("jobs", job, "completed"),
    ];
    for (table, sql) in &starts {
        refused(
            run(&pool, sql).await,
            Rule::IllegalMove,
            &format!("{table}_status_move"),
        );
    }
    for (table, id, status) in moves {
        let sql = format!("UPDATE {table} SET status = '{status}' WHERE id = '{id}'");
        refused(
            run(&pool, &sql).await,
            Rule::IllegalMove,
            &format!("{table}_status_move"),
        );
    }

    // Allowed moves go through, and staying put is always allowed.
    let agent = world.agent.0;
    must(
        &pool,
        &format!("UPDATE agents SET status = 'revoked', revoked_at = now() WHERE id = '{agent}'"),
    )
    .await;
    must(
        &pool,
        &format!("UPDATE agents SET status = status WHERE id = '{agent}'"),
    )
    .await;
    refused(
        run(
            &pool,
            &format!("UPDATE agents SET status = 'active', revoked_at = NULL WHERE id = '{agent}'"),
        )
        .await,
        Rule::IllegalMove,
        "agents_status_move",
    );
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn hld_01_a_hold_is_settled_once_and_only_on_its_own_agents_budget_once_per_intent(
    pool: PgPool,
) {
    let world = db::world(&pool).await;
    let (org, agent, cc_id) = (world.organisation.0, world.agent.0, world.instrument.0);
    let intent = db::intent(&pool, &world, 0, cc(10)).await.0;
    let second = second_agent(&pool, &world).await;
    let second_budget = insert(
        &pool,
        &format!(
            "INSERT INTO budgets (organisation_id, agent_id, instrument_id,
                                  per_payment_limit, daily_limit, max_fee)
             VALUES ('{org}', '{second}', '{cc_id}', 10, 100, 0) RETURNING id"
        ),
    )
    .await;
    let hold = |budget: Uuid, amount: i64| {
        format!(
            "INSERT INTO budget_holds (organisation_id, agent_id, budget_id, intent_id, amount)
             VALUES ('{org}', '{agent}', '{budget}', '{intent}', {amount}) RETURNING id"
        )
    };

    refused(
        run(&pool, &hold(world.budget.0, 0)).await,
        Rule::Invalid,
        "budget_holds_amount_check",
    );
    let held = insert(&pool, &hold(world.budget.0, 10)).await;
    refused(
        run(&pool, &hold(world.budget.0, 10)).await,
        Rule::Taken,
        "budget_holds_one_per_budget",
    );
    refused(
        run(&pool, &hold(second_budget, 10)).await,
        Rule::Unmatched,
        "budget_holds_organisation_id_agent_id_budget_id_fkey",
    );

    let settle = |outcome: &str| {
        format!(
            "INSERT INTO budget_settlements (hold_id, organisation_id, outcome)
             VALUES ('{held}', '{org}', '{outcome}')"
        )
    };
    must(&pool, &settle("posted")).await;
    refused(
        run(&pool, &settle("voided")).await,
        Rule::Taken,
        "budget_settlements_once",
    );
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn app_01_holds_settlements_fees_the_log_and_decisions_refuse_updates_and_deletes(
    pool: PgPool,
) {
    let world = db::world(&pool).await;
    let (org, agent, budget, cc_id) = (
        world.organisation.0,
        world.agent.0,
        world.budget.0,
        world.instrument.0,
    );
    let intent = db::intent(&pool, &world, 0, cc(10)).await.0;
    db::batch(&pool, &world).await; // its creation is the log's first row
    let hold = insert(
        &pool,
        &format!(
            "INSERT INTO budget_holds (organisation_id, agent_id, budget_id, intent_id, amount)
             VALUES ('{org}', '{agent}', '{budget}', '{intent}', 10) RETURNING id"
        ),
    )
    .await;
    for sql in [
        format!(
            "INSERT INTO budget_settlements (hold_id, organisation_id, outcome)
             VALUES ('{hold}', '{org}', 'posted')"
        ),
        format!(
            "INSERT INTO intent_fees (intent_id, organisation_id, rail, seq, instrument_id, amount)
             VALUES ('{intent}', '{org}', 'canton', 0, '{cc_id}', 1)"
        ),
        format!(
            "INSERT INTO decisions (organisation_id, agent_id, idempotency_key, rail, outcome,
                                    reason, request)
             VALUES ('{org}', '{agent}', 'pay_1', 'canton', 'refused', 'over_daily_limit', '{{}}')"
        ),
    ] {
        must(&pool, &sql).await;
    }

    for (table, change) in [
        ("budget_holds", "amount = amount"),
        ("budget_settlements", "outcome = outcome"),
        ("intent_fees", "amount = amount"),
        ("transaction_log", "detail = NULL"),
        ("decisions", "model = 'other'"),
    ] {
        let name = format!("{table}_append_only");
        let update = format!("UPDATE {table} SET {change}");
        refused(run(&pool, &update).await, Rule::Immutable, &name);
        let delete = format!("DELETE FROM {table}");
        refused(run(&pool, &delete).await, Rule::Immutable, &name);
    }
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn rsv_01_a_holding_has_one_live_reservation_released_ones_free_up_and_reservations_are_canton_only(
    pool: PgPool,
) {
    let world = db::world(&pool).await;
    let (org, cc_id) = (world.organisation.0, world.instrument.0);
    let a = db::intent(&pool, &world, 0, cc(10)).await.0;
    let b = db::intent(&pool, &world, 1, cc(10)).await.0;
    let reserve = |intent: Uuid, cid: &str| {
        format!(
            "INSERT INTO reservations (organisation_id, intent_id, instrument_id, holding_cid, amount)
             VALUES ('{org}', '{intent}', '{cc_id}', '{cid}', 5) RETURNING id"
        )
    };
    let end = |id: Uuid, status: &str| {
        format!("UPDATE reservations SET status = '{status}', settled_at = now() WHERE id = '{id}'")
    };

    let first = insert(&pool, &reserve(a, "h1")).await;
    refused(
        run(&pool, &reserve(b, "h1")).await,
        Rule::Taken,
        "reservations_holding_once",
    );
    must(&pool, &end(first, "released")).await;
    let again = insert(&pool, &reserve(b, "h1")).await;
    must(&pool, &end(again, "consumed")).await;
    refused(
        run(&pool, &reserve(a, "h1")).await,
        Rule::Taken,
        "reservations_holding_once",
    );

    let swapped = insert(&pool, &reserve(a, "h2")).await;
    must(&pool, &end(swapped, "replaced")).await;
    refused(
        run(&pool, &reserve(b, "h2")).await,
        Rule::Taken,
        "reservations_holding_once",
    );

    let sql = format!(
        "INSERT INTO reservations (organisation_id, intent_id, rail, instrument_id, holding_cid, amount)
         VALUES ('{org}', '{a}', 'arc', '{cc_id}', 'h3', 5)"
    );
    refused(
        run(&pool, &sql).await,
        Rule::Invalid,
        "reservations_rail_check",
    );
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn sub_01_every_move_of_a_submission_is_logged_chained_by_the_status_it_came_from(
    pool: PgPool,
) {
    let world = db::world(&pool).await;
    let org = world.organisation.0;
    let id = insert(
        &pool,
        &format!(
            r#"INSERT INTO submissions (organisation_id, rail, kind, status, detail)
               VALUES ('{org}', 'canton', 'allocate_party', 'prepare_allowed', '{{"step": 0}}')
               RETURNING id"#
        ),
    )
    .await;
    for change in [
        r#"status = 'prepare_recorded', prepared_hash = '\x01', detail = '{"step": 1}'"#,
        r#"detail = '{"step": 99}'"#, // not a move: nothing logged
        "status = 'preflight', offset_lower_bound = 7, detail = NULL",
        "status = 'submitted'",
        "status = 'confirmed', update_id = 'u1', completion_offset = 9",
    ] {
        must(
            &pool,
            &format!("UPDATE submissions SET {change} WHERE id = '{id}'"),
        )
        .await;
    }
    // A refused move writes nothing either.
    refused(
        run(
            &pool,
            &format!("UPDATE submissions SET status = 'failed' WHERE id = '{id}'"),
        )
        .await,
        Rule::IllegalMove,
        "submissions_status_move",
    );

    // Follow the chain from the first move, never by time.
    let mut rows: Vec<(Option<String>, String, Option<String>)> = sqlx::query_as(
        "SELECT from_status, to_status, detail::text FROM transaction_log WHERE submission_id = $1",
    )
    .bind(id)
    .fetch_all(&pool)
    .await
    .unwrap();
    let mut chain = Vec::new();
    let mut at: Option<String> = None;
    while let Some(next) = rows.iter().position(|row| row.0 == at) {
        let row = rows.swap_remove(next);
        at = Some(row.1.clone());
        chain.push((row.1, row.2));
    }
    assert!(rows.is_empty(), "moves off the chain: {rows:?}");
    let step = |n: u8| Some(format!(r#"{{"step": {n}}}"#));
    assert_eq!(
        chain,
        vec![
            ("prepare_allowed".to_owned(), step(0)),
            ("prepare_recorded".to_owned(), step(1)),
            ("preflight".to_owned(), None),
            ("submitted".to_owned(), None),
            ("confirmed".to_owned(), None),
        ]
    );
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn sub_02_a_submission_writes_ahead_on_its_rail_and_an_arc_nonce_is_used_once(pool: PgPool) {
    let world = db::world(&pool).await;
    let org = world.organisation.0;
    let submission = |rail: &str, status: &str, columns: &str, values: &str| {
        format!(
            "INSERT INTO submissions (organisation_id, rail, kind, status{columns})
             VALUES ('{org}', '{rail}', 'drain', '{status}'{values}) RETURNING id"
        )
    };

    // Canton: no preflight without the offset bound, whether it starts there or moves there.
    refused(
        run(&pool, &submission("canton", "preflight", "", "")).await,
        Rule::Invalid,
        "submissions_canton_write_ahead",
    );
    let command = insert(&pool, &submission("canton", "prepare_allowed", "", "")).await;
    must(
        &pool,
        &format!("UPDATE submissions SET status = 'prepare_recorded' WHERE id = '{command}'"),
    )
    .await;
    refused(
        run(
            &pool,
            &format!("UPDATE submissions SET status = 'preflight' WHERE id = '{command}'"),
        )
        .await,
        Rule::Invalid,
        "submissions_canton_write_ahead",
    );
    must(
        &pool,
        &format!(
            "UPDATE submissions SET status = 'preflight', offset_lower_bound = 3 WHERE id = '{command}'"
        ),
    )
    .await;
    refused(
        run(&pool, &submission("canton", "signed", "", "")).await,
        Rule::Invalid,
        "submissions_status_per_rail",
    );

    // Arc: the relayer, its account nonce and the hash are written ahead, and only on Arc.
    let relayer = insert(
        &pool,
        "INSERT INTO relayers (address, kms_key_id) VALUES ('0x' || repeat('a', 40), 'kms-1')
         RETURNING id",
    )
    .await;
    let relayer_column = format!(", '{relayer}'");
    refused(
        run(
            &pool,
            &submission("canton", "prepare_allowed", ", relayer_id", &relayer_column),
        )
        .await,
        Rule::Invalid,
        "submissions_canton_has_no_arc_fields",
    );
    refused(
        run(&pool, &submission("arc", "signed", "", "")).await,
        Rule::Invalid,
        "submissions_arc_write_ahead",
    );
    let arc = |hash: &str| {
        submission(
            "arc",
            "signed",
            ", relayer_id, account_nonce, tx_hashes",
            &format!(", '{relayer}', 0, ARRAY['{hash}']"),
        )
    };
    insert(&pool, &arc("0xaaa")).await;
    refused(
        run(&pool, &arc("0xbbb")).await,
        Rule::Taken,
        "submissions_arc_nonce",
    );
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn job_01_one_job_per_request_a_lease_only_while_processing_and_attempts_within_the_maximum(
    pool: PgPool,
) {
    let world = db::world(&pool).await;
    let org = world.organisation.0;
    let job = format!(
        "INSERT INTO jobs (organisation_id, kind, request_hash, payload)
         VALUES ('{org}', 'allocate_party', decode(repeat('ab', 32), 'hex'), '{{}}') RETURNING id"
    );
    let id = insert(&pool, &job).await;
    refused(run(&pool, &job).await, Rule::Taken, "jobs_request");

    let set = |change: &str| format!("UPDATE jobs SET {change} WHERE id = '{id}'");
    let cases = [
        (set("status = 'processing'"), "jobs_lease_while_processing"),
        (
            set("lease_owner = 'w', lease_until = now()"),
            "jobs_lease_while_processing",
        ),
        (
            set("status = 'processing', lease_owner = 'w'"),
            "jobs_lease",
        ),
        (set("attempts = max_attempts + 1"), "jobs_attempts"),
    ];
    for (sql, name) in &cases {
        refused(run(&pool, sql).await, Rule::Invalid, name);
    }

    must(
        &pool,
        &set("status = 'processing', lease_owner = 'w', lease_until = now(), attempts = 1"),
    )
    .await;
    refused(
        run(
            &pool,
            &set("status = 'completed', lease_owner = NULL, lease_until = NULL"),
        )
        .await,
        Rule::Invalid,
        "jobs_completed_at",
    );
    must(
        &pool,
        &set("status = 'completed', lease_owner = NULL, lease_until = NULL, completed_at = now()"),
    )
    .await;
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn key_01_an_api_key_is_only_a_unique_32_byte_hmac_and_a_request_nonce_is_accepted_once(
    pool: PgPool,
) {
    let ours = db::world(&pool).await;
    let theirs = db::world(&pool).await;
    let key = |world: &World, bytes: i32| {
        format!(
            "INSERT INTO api_keys (organisation_id, mode, key_hmac, pepper_version, label)
             VALUES ('{}', 'live', decode(repeat('cd', {bytes}), 'hex'), 1, 'ci')",
            world.organisation.0
        )
    };
    refused(
        run(&pool, &key(&ours, 31)).await,
        Rule::Invalid,
        "api_keys_key_hmac_check",
    );
    must(&pool, &key(&ours, 32)).await;
    refused(
        run(&pool, &key(&theirs, 32)).await,
        Rule::Taken,
        "api_keys_hmac",
    );

    let nonce = |world: &World| {
        format!(
            "INSERT INTO request_nonces (organisation_id, agent_id, nonce, expires_at)
             VALUES ('{}', '{}', 'n-1', now() + interval '5 minutes')",
            world.organisation.0, world.agent.0
        )
    };
    must(&pool, &nonce(&ours)).await;
    refused(
        run(&pool, &nonce(&ours)).await,
        Rule::Taken,
        "request_nonces_once",
    );
    must(&pool, &nonce(&theirs)).await; // another agent's nonces are its own
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn dec_01_an_admitted_decision_names_its_intent_and_a_refused_one_its_reason(pool: PgPool) {
    let world = db::world(&pool).await;
    let (org, agent) = (world.organisation.0, world.agent.0);
    let intent = format!("'{}'", db::intent(&pool, &world, 0, cc(10)).await.0);
    let decision = |key: &str, intent: &str, outcome: &str, reason: &str| {
        format!(
            "INSERT INTO decisions (organisation_id, agent_id, idempotency_key, intent_id, rail,
                                    outcome, reason, request)
             VALUES ('{org}', '{agent}', '{key}', {intent}, 'canton', '{outcome}', {reason}, '{{}}')"
        )
    };
    let reason = "'over_daily_limit'";

    for (named, outcome, why) in [
        ("NULL", "admitted", "NULL"),
        (intent.as_str(), "admitted", reason),
        ("NULL", "refused", "NULL"),
        (intent.as_str(), "refused", reason),
    ] {
        refused(
            run(&pool, &decision("pay_bad", named, outcome, why)).await,
            Rule::Invalid,
            "decisions_outcome",
        );
    }
    must(
        &pool,
        &decision("pay_admitted", &intent, "admitted", "NULL"),
    )
    .await;
    must(&pool, &decision("pay_refused", "NULL", "refused", reason)).await;
}

/// How many random sequences `hld_05` runs, each in its own world.
const CASES: usize = 20;

/// One step of `hld_05`: place a hold, or post or void one of the holds placed so far
/// (picked by index, modulo how many there are).
#[derive(Debug, Clone, Copy)]
enum Op {
    Hold { amount: i128, fee: i128 },
    Post(usize),
    Void(usize),
}

/// A hold in the model: open, posted or voided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    Open,
    Posted,
    Voided,
}

/// Up to 39 steps. Amounts stay within the per-payment limit (50 CC) and fees within
/// the maximum (1 CC), so only the daily limit can refuse a hold.
fn ops() -> impl Strategy<Value = Vec<Op>> {
    let op = prop_oneof![
        3 => (1u8..=50, 0u8..=1).prop_map(|(amount, fee)| Op::Hold {
            amount: i128::from(amount),
            fee: i128::from(fee),
        }),
        1 => any::<usize>().prop_map(Op::Post),
        1 => any::<usize>().prop_map(Op::Void),
    ];
    prop::collection::vec(op, 1..40)
}

/// What the model says the rolling day holds: every hold not voided, in whole CC.
fn counted(holds: &[(IntentId, i128, Held)]) -> i128 {
    holds
        .iter()
        .filter(|hold| hold.2 != Held::Voided)
        .map(|hold| hold.1)
        .sum()
}

/// Runs `ops` against a fresh world and checks the database against the model after
/// every step.
async fn holds_follow_the_model(pool: &PgPool, ops: &[Op]) {
    let world = db::world(pool).await;
    let mut holds: Vec<(IntentId, i128, Held)> = Vec::new();
    for (nonce, op) in (0_i64..).zip(ops) {
        match *op {
            Op::Hold { amount, fee } => {
                let intent = db::intent(pool, &world, nonce, cc(amount)).await;
                let hold = NewHold {
                    organisation: world.organisation,
                    agent: world.agent,
                    budget: world.budget,
                    intent,
                    amount: cc(amount),
                    fee: cc(fee),
                };
                let mut tx = pool.begin().await.unwrap();
                let outcome = budgets::hold(&mut tx, &hold).await.unwrap();
                tx.commit().await.unwrap();
                let used = counted(&holds);
                if used + amount + fee <= DAILY_CC {
                    assert!(
                        matches!(outcome, HoldOutcome::Held(_)),
                        "{outcome:?}: {ops:?}"
                    );
                    holds.push((intent, amount + fee, Held::Open));
                } else {
                    assert_eq!(
                        outcome,
                        HoldOutcome::OverDailyLimit { used: cc(used) },
                        "{ops:?}"
                    );
                }
            }
            Op::Post(pick) | Op::Void(pick) => {
                if holds.is_empty() {
                    continue;
                }
                let index = pick % holds.len();
                let (intent, _, state) = holds[index];
                let (settlement, after) = match op {
                    Op::Post(_) => (Settlement::Post, Held::Posted),
                    _ => (Settlement::Void, Held::Voided),
                };
                let mut conn = pool.acquire().await.unwrap();
                let settled = budgets::settle_holds(&mut conn, intent, settlement)
                    .await
                    .unwrap();
                if state == Held::Open {
                    assert_eq!(settled, 1, "{ops:?}");
                    holds[index].2 = after;
                } else {
                    assert_eq!(settled, 0, "settled twice: {ops:?}");
                }
            }
        }
        let mut conn = pool.acquire().await.unwrap();
        let used = budgets::used_in_window(&mut conn, world.budget)
            .await
            .unwrap();
        assert_eq!(used, cc(counted(&holds)), "{ops:?}");
        assert!(counted(&holds) <= DAILY_CC, "{ops:?}");
    }
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn hld_05_random_holds_posts_and_voids_never_pass_the_daily_limit(pool: PgPool) {
    // proptest draws each case; the database runs it. sqlx's test runtime can't block
    // inside proptest's runner, so cases aren't shrunk: a failure prints its steps.
    let mut runner = TestRunner::default();
    for _ in 0..CASES {
        let case = ops().new_tree(&mut runner).unwrap().current();
        holds_follow_the_model(&pool, &case).await;
    }
}
