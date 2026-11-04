//! L1: the database's own rules, tested against a real Postgres 18 (BUILD_README §4).
//!
//! Each test gets a fresh database with every migration applied: `#[sqlx::test]`
//! creates it on the server in `DATABASE_URL`, runs the test, and drops it. A test then
//! tries to break one rule and checks that Postgres refuses.
//!
//! Start the database first: `docker compose -f dev/compose.yml up -d --wait`
//! (`dev/README.md`).

use sqlx::PgPool;

/// Every table the baseline creates, in byte order.
const TABLES: [&str; 22] = [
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
    "submissions",
    "transaction_log",
];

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
