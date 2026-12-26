//! Builders for the L1 tests (BUILD_README §4). [`world`] makes the key scenario's
//! research firm (§1): an organisation with an active agent, a Canton rail account, an
//! active delegation, one receiver, and a CC budget of 50 CC per payment and 500 CC a
//! day. A test then writes only the rows it is about.
//!
//! These use plain runtime queries, not sqlx's checked macros, so test setup never
//! needs the saved query data. Every unique value is random, so one test database can
//! hold several worlds.

use lg_core::Amount;
use lg_store::ids::{
    AgentId, BudgetId, DelegationId, InstrumentId, IntentId, OrganisationId, RailAccountId,
    ReceiverId, SubmissionId,
};
use sqlx::PgPool;
use sqlx::types::Uuid;

/// Base units in one CC (10 decimals).
pub const CC: i128 = 10_000_000_000;

/// The world's budget: per payment, per rolling day, and the largest fee, in whole CC.
pub const PER_PAYMENT_CC: i128 = 50;
/// See [`PER_PAYMENT_CC`].
pub const DAILY_CC: i128 = 500;
/// See [`PER_PAYMENT_CC`].
pub const MAX_FEE_CC: i128 = 1;

/// `whole` CC as an amount.
pub fn cc(whole: i128) -> Amount {
    Amount::from_units(whole * CC).expect("a CC amount in range")
}

/// A complete, valid set of rows for one organisation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct World {
    /// The organisation.
    pub organisation: OrganisationId,
    /// Canton Coin, shared by every world in the database.
    pub instrument: InstrumentId,
    /// An active agent.
    pub agent: AgentId,
    /// The organisation's active Canton party.
    pub rail_account: RailAccountId,
    /// The agent's active delegation on Canton.
    pub delegation: DelegationId,
    /// One receiver on the allowlist.
    pub receiver: ReceiverId,
    /// The agent's CC budget.
    pub budget: BudgetId,
}

/// Makes a [`World`].
pub async fn world(pool: &PgPool) -> World {
    let organisation: Uuid = sqlx::query_scalar(
        "INSERT INTO organisations (name) VALUES ('Research firm') RETURNING id",
    )
    .fetch_one(pool)
    .await
    .expect("organisation");

    let instrument: Uuid = sqlx::query_scalar(
        "INSERT INTO instruments (rail, symbol, admin, ledger_id, decimals)
         VALUES ('canton', 'CC', 'DSO::1220dso', 'Amulet', 10)
         ON CONFLICT ON CONSTRAINT instruments_ledger_ref
             DO UPDATE SET decimals = EXCLUDED.decimals
         RETURNING id",
    )
    .fetch_one(pool)
    .await
    .expect("instrument");

    let agent: Uuid = sqlx::query_scalar(
        "INSERT INTO agents (organisation_id, name) VALUES ($1, 'research-llm') RETURNING id",
    )
    .bind(organisation)
    .fetch_one(pool)
    .await
    .expect("agent");
    activate(pool, "agents", agent).await;

    let rail_account: Uuid = sqlx::query_scalar(
        "INSERT INTO rail_accounts (organisation_id, rail, ledger_ref)
         VALUES ($1, 'canton', 'org::' || gen_random_uuid())
         RETURNING id",
    )
    .bind(organisation)
    .fetch_one(pool)
    .await
    .expect("rail account");
    activate(pool, "rail_accounts", rail_account).await;

    let delegation: Uuid = sqlx::query_scalar(
        "INSERT INTO delegations (organisation_id, agent_id, rail, rail_account_id,
                                  registration_id, provider, agent_key)
         VALUES ($1, $2, 'canton', $3, gen_random_uuid()::text, 'c8-validator::1220c8',
                 '3056301006072a8648ce3d020106052b8104000a0342000400')
         RETURNING id",
    )
    .bind(organisation)
    .bind(agent)
    .bind(rail_account)
    .fetch_one(pool)
    .await
    .expect("delegation");
    activate(pool, "delegations", delegation).await;

    let receiver: Uuid = sqlx::query_scalar(
        "INSERT INTO receivers (organisation_id, rail, address, label)
         VALUES ($1, 'canton', 'vendor::' || gen_random_uuid(), 'Vendor A')
         RETURNING id",
    )
    .bind(organisation)
    .fetch_one(pool)
    .await
    .expect("receiver");

    let budget: Uuid = sqlx::query_scalar(
        "INSERT INTO budgets (organisation_id, agent_id, instrument_id,
                              per_payment_limit, daily_limit, max_fee)
         VALUES ($1, $2, $3, $4::text::numeric, $5::text::numeric, $6::text::numeric)
         RETURNING id",
    )
    .bind(organisation)
    .bind(agent)
    .bind(instrument)
    .bind(cc(PER_PAYMENT_CC).units().to_string())
    .bind(cc(DAILY_CC).units().to_string())
    .bind(cc(MAX_FEE_CC).units().to_string())
    .fetch_one(pool)
    .await
    .expect("budget");

    World {
        organisation: OrganisationId(organisation),
        instrument: InstrumentId(instrument),
        agent: AgentId(agent),
        rail_account: RailAccountId(rail_account),
        delegation: DelegationId(delegation),
        receiver: ReceiverId(receiver),
        budget: BudgetId(budget),
    }
}

/// A pending intent from the world's agent to its receiver, at `nonce`.
pub async fn intent(pool: &PgPool, world: &World, nonce: i64, amount: Amount) -> IntentId {
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO intents (organisation_id, agent_id, rail, delegation_id, receiver_id,
                              instrument_id, idempotency_key, nonce, amount, expiry_micros,
                              memo, signature)
         VALUES ($1, $2, 'canton', $3, $4, $5, gen_random_uuid()::text, $6,
                 $7::text::numeric, 1, 'test payment', '\\x01'::bytea)
         RETURNING id",
    )
    .bind(world.organisation.0)
    .bind(world.agent.0)
    .bind(world.delegation.0)
    .bind(world.receiver.0)
    .bind(world.instrument.0)
    .bind(nonce)
    .bind(amount.units().to_string())
    .fetch_one(pool)
    .await
    .expect("intent");
    IntentId(id)
}

/// A Canton drain batch in `preflight`, its offset bound recorded (the write-ahead).
pub async fn batch(pool: &PgPool, world: &World) -> SubmissionId {
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO submissions (organisation_id, rail, kind, status, offset_lower_bound)
         VALUES ($1, 'canton', 'drain', 'preflight', 0)
         RETURNING id",
    )
    .bind(world.organisation.0)
    .fetch_one(pool)
    .await
    .expect("batch");
    SubmissionId(id)
}

/// Ends every lease now, as if its holder had been gone for longer than it lasts. A test
/// that waited out a short lease instead would fail on a machine slow enough to lose it
/// early.
pub async fn leases_run_out(pool: &PgPool) {
    sqlx::query(
        "UPDATE submissions SET lease_until = now() - interval '1 second'
         WHERE lease_until IS NOT NULL",
    )
    .execute(pool)
    .await
    .expect("leases run out");
}

/// Moves a freshly made row to `active` (each table starts at `pending` or `prepared`).
async fn activate(pool: &PgPool, table: &str, id: Uuid) {
    // `table` is one of this module's own literals, never input.
    let sql = format!("UPDATE {table} SET status = 'active' WHERE id = $1");
    sqlx::query(&sql)
        .bind(id)
        .execute(pool)
        .await
        .expect("activate");
}
