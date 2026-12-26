//! L2: registering and revoking agents, and accepting deposits (milestone 7, ADR 0010),
//! against a real Postgres 18 and a scripted ledger ([`FakeAuthority`] over a
//! [`FakeRail`]). Each test gets a fresh database.
//!
//! Start the database first: `docker compose -f dev/compose.yml up -d --wait`
//! (`dev/README.md`).

#![allow(clippy::unwrap_used, missing_docs)]

use std::sync::Arc;
use std::time::Duration;

use lg_core::canton_v3::{Instrument, InstrumentId, PartyId};
use lg_core::{Decimals, Reason};
use lg_engine::admin;
use lg_engine::chore::{Chore, Progress};
use lg_engine::grants::SettleSigned;
use lg_engine::keys::{KeyMode, Pepper};
use lg_engine::onboarding::{Onboarding, Settings};
use lg_engine::organisation_api::{
    AgentStatus, AgentView, BudgetRequest, Caller, OpenAccount, OrgError, OrganisationApi, Purpose,
    ReceiverView, RegisterAgent, RequestStatus, Role, SigningContent, SigningRequestView,
};
use lg_rail::{LedgerError, Rail, UnknownKind};
use lg_store::{PgPool, instruments};
use lg_testkit::db::leases_run_out;
use lg_testkit::{FakeAuthority, FakeRail, Opening, TestAgentKey, TestOrgKey};

const MINUTES: Duration = Duration::from_secs(600);
/// Longer than any test: a lease ends when the test says so ([`leases_run_out`]).
const LEASE: Duration = Duration::from_secs(150);
const DSO: &str = "DSO::1220dso";

fn pepper() -> Pepper {
    Pepper::new(1, vec![42; 32]).unwrap()
}

fn engine(
    pool: &PgPool,
    ledger: &FakeAuthority,
    request_ttl: Duration,
) -> Onboarding<FakeAuthority> {
    let settings = Settings {
        request_ttl,
        lease: LEASE,
        instance: "test-api".to_owned(),
    };
    Onboarding::new(pool.clone(), ledger.clone(), pepper(), settings)
}

/// An organisation with an open account, and the engine it talks to.
struct Org {
    pool: PgPool,
    rail: Arc<FakeRail>,
    ledger: FakeAuthority,
    engine: Onboarding<FakeAuthority>,
    owner: Caller,
    key: TestOrgKey,
    account_id: String,
    party: String,
}

impl Org {
    async fn new(pool: &PgPool) -> Org {
        let rail = Arc::new(FakeRail::new("c8-validator::1220c8"));
        let ledger = FakeAuthority::over(rail.clone());
        let engine = engine(pool, &ledger, MINUTES);
        let issued =
            admin::create_organisation(pool, &pepper(), "Acme", "ops@acme.example", KeyMode::Test)
                .await
                .unwrap();
        let owner = engine.authenticate(&issued.api_key).await.unwrap();
        let key = TestOrgKey::new(3);
        let request = OpenAccount {
            rail: "canton".to_owned(),
            public_key_hex: key.public_hex(),
        };
        let account = engine.open_account(&owner, request).await.unwrap();
        let mut conn = pool.acquire().await.unwrap();
        instruments::list_canton(&mut conn, "CC", DSO, "Amulet", 10)
            .await
            .unwrap();
        let org = Org {
            pool: pool.clone(),
            rail,
            ledger,
            engine,
            owner,
            key,
            account_id: account.rail_account_id,
            party: account.party_id.unwrap(),
        };
        org.sign(&account.signing_request.unwrap()).await.unwrap();
        org
    }

    /// From now on its signing requests wait `ttl` for their signature.
    fn requests_wait(&mut self, ttl: Duration) {
        self.engine = engine(&self.pool, &self.ledger, ttl);
    }

    async fn sign(&self, request: &SigningRequestView) -> Result<SigningRequestView, OrgError> {
        let signature = self.key.sign_hex(&hex::decode(&request.hash_hex).unwrap());
        self.engine
            .sign(&self.owner, &request.signing_request_id, &signature)
            .await
    }

    async fn register(&self, request: RegisterAgent) -> Result<AgentView, OrgError> {
        self.engine.register_agent(&self.owner, request).await
    }

    async fn agent(&self, id: &str) -> AgentView {
        self.engine.agent(&self.owner, id).await.unwrap()
    }

    async fn revoke(&self, id: &str) -> Result<AgentView, OrgError> {
        self.engine.revoke_agent(&self.owner, id).await
    }

    /// An agent registered and signed for.
    async fn active_agent(&self, key: u64) -> AgentView {
        let agent = self.register(research_llm(key)).await.unwrap();
        self.sign(&agent.signing_request.unwrap()).await.unwrap();
        self.agent(&agent.agent_id).await
    }

    async fn on_ledger(&self, agent: &AgentView) -> bool {
        self.rail
            .delegation(&self.party, &agent.registration_id)
            .await
            .unwrap()
            .is_some()
    }

    async fn count(&self, sql: &str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(&self.pool).await.unwrap()
    }
}

fn budget(instrument: &str, per_payment: &str, daily: &str, max_fee: &str) -> BudgetRequest {
    BudgetRequest {
        instrument: instrument.to_owned(),
        per_payment: per_payment.to_owned(),
        daily: daily.to_owned(),
        max_fee: max_fee.to_owned(),
        duplicate_window_seconds: None,
    }
}

fn receiver(label: &str, address: &str) -> ReceiverView {
    ReceiverView {
        label: label.to_owned(),
        rail: "canton".to_owned(),
        address: address.to_owned(),
    }
}

/// The key scenario's agent: 50 CC per payment, 500 a day, three vendors.
fn research_llm(key: u64) -> RegisterAgent {
    RegisterAgent {
        name: "research-llm".to_owned(),
        rail: "canton".to_owned(),
        agent_public_key_der_hex: TestAgentKey::from_index(key).public_key().to_der_hex(),
        budgets: vec![budget("CC", "50", "500", "1")],
        receivers: vec![
            receiver("vendor_a", "vendor-a::1220aa"),
            receiver("vendor_b", "vendor-b::1220bb"),
            receiver("vendor_c", "vendor-c::1220cc"),
        ],
        max_expiry_seconds: None,
    }
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn agt_02_an_owner_registers_an_agent_and_one_signature_puts_it_to_work(pool: PgPool) {
    let org = Org::new(&pool).await;
    let member = Caller {
        role: Role::Member,
        ..org.owner.clone()
    };
    assert_eq!(
        org.engine.register_agent(&member, research_llm(7)).await,
        Err(OrgError::Forbidden)
    );

    let agent = org.register(research_llm(7)).await.unwrap();
    assert_eq!(agent.status, AgentStatus::Pending);
    let request = agent.signing_request.clone().unwrap();
    assert_eq!(
        (request.purpose, request.status, request.agent_id.as_deref()),
        (
            Purpose::RegisterAgent,
            RequestStatus::AwaitingSignature,
            Some(agent.agent_id.as_str())
        )
    );
    assert_eq!(request.party_id, org.party);
    assert!(matches!(
        request.content,
        SigningContent::PreparedTransaction { .. }
    ));
    assert!(!org.on_ledger(&agent).await, "nothing before the signature");

    let signed = org.sign(&request).await.unwrap();
    assert_eq!(signed.status, RequestStatus::Confirmed);
    let active = org.agent(&agent.agent_id).await;
    assert_eq!(
        (active.status, active.signing_request.as_ref()),
        (AgentStatus::Active, None)
    );
    assert!(org.on_ledger(&agent).await);
    // The delegation holds the key the agent signs with, for our provider.
    let delegation = org
        .rail
        .delegation(&org.party, &agent.registration_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (delegation.agent_key, delegation.provider),
        (
            research_llm(7).agent_public_key_der_hex,
            "c8-validator::1220c8".to_owned()
        )
    );

    // Members see the agent, what it may spend and whom it may pay; strangers don't.
    assert_eq!(org.engine.agents(&member).await.unwrap(), [active]);
    let budgets = org.engine.budgets(&member, &agent.agent_id).await.unwrap();
    let shown: Vec<[&str; 6]> = budgets
        .iter()
        .map(|b| {
            [
                b.instrument.as_str(),
                &b.per_payment,
                &b.daily,
                &b.max_fee,
                &b.used_last_24h,
                &b.left_now,
            ]
        })
        .collect();
    assert_eq!(shown, [["CC", "50", "500", "1", "0", "500"]]);
    assert_eq!(
        org.engine.receivers(&member).await.unwrap(),
        research_llm(7).receivers
    );
    let other = admin::create_organisation(&pool, &pepper(), "Other", "a@b.example", KeyMode::Test)
        .await
        .unwrap();
    let stranger = org.engine.authenticate(&other.api_key).await.unwrap();
    assert_eq!(
        org.engine.agent(&stranger, &agent.agent_id).await,
        Err(OrgError::NotFound)
    );
    assert_eq!(
        org.engine.revoke_agent(&stranger, &agent.agent_id).await,
        Err(OrgError::NotFound)
    );
    assert_eq!(
        org.engine.budgets(&stranger, &agent.agent_id).await,
        Err(OrgError::NotFound)
    );
    assert!(org.engine.agents(&stranger).await.unwrap().is_empty());
    // An organisation without an account has nothing for an agent to pay from.
    assert!(matches!(
        org.engine.register_agent(&stranger, research_llm(8)).await,
        Err(OrgError::Conflict(_))
    ));
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn agt_03_a_registration_that_makes_no_sense_is_refused_before_the_ledger_is_asked(
    pool: PgPool,
) {
    let org = Org::new(&pool).await;
    let with = |change: &dyn Fn(&mut RegisterAgent)| {
        let mut request = research_llm(7);
        change(&mut request);
        request
    };
    let own = org.party.clone();
    for (request, what) in [
        (with(&|r| r.rail = "arc".to_owned()), "rail"),
        (with(&|r| r.name = "  ".to_owned()), "name"),
        (with(&|r| r.name = "a\u{7}b".to_owned()), "control"),
        (
            with(&|r| r.agent_public_key_der_hex = "3056".to_owned()),
            "agent_public_key_der_hex",
        ),
        (with(&|r| r.max_expiry_seconds = Some(0)), "expiry"),
        (with(&|r| r.max_expiry_seconds = Some(3601)), "expiry"),
        (with(&|r| r.budgets.clear()), "budgets"),
        (
            with(&|r| r.budgets.push(budget("CC", "1", "1", "0"))),
            "two budgets",
        ),
        (
            with(&|r| r.budgets = vec![budget("CBTC", "1", "1", "0")]),
            "no instrument",
        ),
        (
            with(&|r| r.budgets = vec![budget("CC", "0", "1", "0")]),
            "above zero",
        ),
        (
            with(&|r| r.budgets = vec![budget("CC", "50", "49", "0")]),
            "daily",
        ),
        (
            with(&|r| r.budgets = vec![budget("CC", "0.00000000001", "1", "0")]),
            "per_payment",
        ),
        (
            with(&|r| r.receivers[0].label = "Vendor A".to_owned()),
            "label",
        ),
        (
            with(&|r| r.receivers[0].address = "vendor a".to_owned()),
            "vendor_a",
        ),
        (
            with(&|r| r.receivers[1].label = "vendor_a".to_owned()),
            "twice",
        ),
        (
            with(&|r| r.receivers[1].address = own.clone()),
            "own account",
        ),
    ] {
        match org.register(request).await {
            Err(OrgError::Invalid(why)) => assert!(why.contains(what), "{what}: {why}"),
            other => panic!("{what}: {other:?}"),
        }
    }
    assert_eq!(org.count("SELECT count(*) FROM agents").await, 0);
    assert_eq!(org.count("SELECT count(*) FROM receivers").await, 0);
    assert_eq!(
        org.count("SELECT count(*) FROM submissions WHERE kind = 'register_agent'")
            .await,
        0
    );
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn agt_04_one_key_has_one_live_delegation_and_a_registration_is_all_or_nothing(pool: PgPool) {
    let org = Org::new(&pool).await;
    let first = org.register(research_llm(7)).await.unwrap();
    // The same key again, while the first waits for its signature and once it is active.
    assert!(matches!(
        org.register(research_llm(7)).await,
        Err(OrgError::Conflict(_))
    ));
    org.sign(&first.signing_request.unwrap()).await.unwrap();
    assert!(matches!(
        org.register(research_llm(7)).await,
        Err(OrgError::Conflict(_))
    ));

    // A label that means another address, and an address known by another label: refused,
    // and nothing of the registration stays.
    for clash in [
        receiver("vendor_a", "someone-else::1220ee"),
        receiver("vendor_z", "vendor-a::1220aa"),
    ] {
        let mut request = research_llm(8);
        request.receivers = vec![receiver("vendor_new", "vendor-new::1220dd"), clash];
        assert!(matches!(
            org.register(request).await,
            Err(OrgError::Conflict(_))
        ));
    }
    assert_eq!(org.count("SELECT count(*) FROM agents").await, 1);
    assert_eq!(org.count("SELECT count(*) FROM receivers").await, 3);

    // The ledger can't prepare it: the same, and trying again works.
    org.ledger
        .fail_next_proposal(LedgerError::unknown(UnknownKind::Timeout, "no answer"));
    assert!(matches!(
        org.register(research_llm(8)).await,
        Err(OrgError::Unavailable(_))
    ));
    assert_eq!(org.count("SELECT count(*) FROM agents").await, 1);
    assert_eq!(
        org.count("SELECT count(*) FROM submissions WHERE status = 'prepare_allowed'")
            .await,
        0
    );
    // An approved receiver may be named again by the next agent.
    let second = org.register(research_llm(8)).await.unwrap();
    assert_ne!(second.registration_id, first.registration_id);
    assert_eq!(org.count("SELECT count(*) FROM receivers").await, 3);
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn agt_05_an_expired_or_refused_registration_can_be_made_again(pool: PgPool) {
    let mut org = Org::new(&pool).await;
    // With no time to wait, the request has expired by the time it is answered.
    org.requests_wait(Duration::ZERO);
    let expired = org.register(research_llm(7)).await.unwrap();
    assert_eq!(expired.signing_request, None);
    org.requests_wait(MINUTES);
    let id: String = sqlx::query_scalar(
        "SELECT id::text FROM signing_requests WHERE purpose = 'register_agent'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let request = org.engine.signing_request(&org.owner, &id).await.unwrap();
    assert_eq!(request.status, RequestStatus::Expired);
    assert!(matches!(
        org.sign(&request).await,
        Err(OrgError::Conflict(_))
    ));

    // The same key, registered again: the expired one is given up.
    let again = org.register(research_llm(7)).await.unwrap();
    assert_eq!(
        org.agent(&expired.agent_id).await.status,
        AgentStatus::Revoked
    );

    // The ledger refuses this one: it failed, and so did its agent.
    org.ledger.will(Opening::Refuses("not vetted".to_owned()));
    let refused = org.sign(&again.signing_request.unwrap()).await.unwrap();
    assert_eq!(
        (refused.status, refused.failure.as_deref()),
        (RequestStatus::Failed, Some("not vetted"))
    );
    assert_eq!(
        org.agent(&again.agent_id).await.status,
        AgentStatus::Revoked
    );

    org.ledger.will(Opening::Allocates);
    let third = org.register(research_llm(7)).await.unwrap();
    org.sign(&third.signing_request.unwrap()).await.unwrap();
    assert_eq!(org.agent(&third.agent_id).await.status, AgentStatus::Active);
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn agt_06_revoking_stops_an_agent_at_once_and_then_takes_it_off_the_ledger(pool: PgPool) {
    let org = Org::new(&pool).await;
    let agent = org.active_agent(7).await;
    let member = Caller {
        role: Role::Member,
        ..org.owner.clone()
    };

    // Stopping is easy: a member may, and it holds even while the ledger is away.
    org.ledger
        .fail_next_proposal(LedgerError::unknown(UnknownKind::Timeout, "no answer"));
    assert!(matches!(
        org.engine.revoke_agent(&member, &agent.agent_id).await,
        Err(OrgError::Unavailable(_))
    ));
    assert_eq!(
        org.agent(&agent.agent_id).await.status,
        AgentStatus::Revoked
    );

    // Asked again, it answers with what the owner signs; and once more, with the same.
    let revoked = org
        .engine
        .revoke_agent(&member, &agent.agent_id)
        .await
        .unwrap();
    let request = revoked.signing_request.unwrap();
    assert_eq!(request.purpose, Purpose::RevokeAgent);
    let same = org.revoke(&agent.agent_id).await.unwrap();
    assert_eq!(
        same.signing_request.unwrap().signing_request_id,
        request.signing_request_id
    );
    assert!(org.on_ledger(&agent).await);
    org.sign(&request).await.unwrap();
    assert!(!org.on_ledger(&agent).await);

    // Revoked for good: nothing more to sign, and its key can be registered anew.
    let done = org.revoke(&agent.agent_id).await.unwrap();
    assert_eq!(
        (done.status, done.signing_request),
        (AgentStatus::Revoked, None)
    );
    assert!(org.register(research_llm(7)).await.is_ok());
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn agt_07_revoking_an_agent_the_ledger_doesnt_have_needs_no_signature(pool: PgPool) {
    let org = Org::new(&pool).await;
    // Never signed for: its registration can't be signed any more.
    let unsigned = org.register(research_llm(7)).await.unwrap();
    let request = unsigned.signing_request.clone().unwrap();
    let revoked = org.revoke(&unsigned.agent_id).await.unwrap();
    assert_eq!(
        (revoked.status, revoked.signing_request),
        (AgentStatus::Revoked, None)
    );
    assert!(matches!(
        org.sign(&request).await,
        Err(OrgError::Conflict(_))
    ));
    assert!(!org.on_ledger(&unsigned).await);

    // Already off the ledger, by the organisation's own hand.
    let gone = org.active_agent(8).await;
    org.rail.revoke(&gone.registration_id);
    let revoked = org.revoke(&gone.agent_id).await.unwrap();
    assert_eq!(
        (revoked.status, revoked.signing_request),
        (AgentStatus::Revoked, None)
    );
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn agt_08_a_signed_action_whose_answer_was_lost_is_finished_once_by_a_read_or_the_worker(
    pool: PgPool,
) {
    let org = Org::new(&pool).await;
    let worker = SettleSigned(Onboarding::new(
        pool.clone(),
        org.ledger.clone(),
        pepper(),
        Settings {
            lease: LEASE,
            instance: "test-worker".to_owned(),
            ..Settings::default()
        },
    ));

    // The delegation was made, but the answer never came back. A read finds out.
    let lost = org.register(research_llm(7)).await.unwrap();
    org.ledger.will(Opening::LosesTheAnswer);
    let sent = org.sign(&lost.signing_request.unwrap()).await.unwrap();
    assert_eq!(sent.status, RequestStatus::Submitted);
    let while_leased = org.agent(&lost.agent_id).await;
    assert_eq!(while_leased.status, AgentStatus::Pending);
    leases_run_out(&pool).await;
    assert_eq!(org.agent(&lost.agent_id).await.status, AgentStatus::Active);
    assert_eq!(org.ledger.executions().len(), 1, "never sent twice");

    // Nothing arrived at all: the worker sends the same signed transaction again.
    let stalled = org.register(research_llm(8)).await.unwrap();
    org.ledger.will(Opening::Stalls);
    let request = stalled.signing_request.unwrap();
    org.sign(&request).await.unwrap();
    assert_eq!(worker.run().await, Ok(Progress::default()), "still leased");
    leases_run_out(&pool).await;
    org.ledger.will(Opening::Allocates);
    assert_eq!(worker.run().await.unwrap().done, 1);
    assert_eq!(
        org.agent(&stalled.agent_id).await.status,
        AgentStatus::Active
    );
    let sent = org.ledger.executions();
    assert_eq!(
        sent[1..],
        [
            request.signing_request_id.clone(),
            request.signing_request_id
        ]
    );

    // Revoked while its own registration is still unknown: stopped here, and once the
    // ledger turns out to have it, there is something to take back.
    let raced = org.register(research_llm(9)).await.unwrap();
    org.ledger.will(Opening::LosesTheAnswer);
    org.sign(&raced.signing_request.unwrap()).await.unwrap();
    let stopped = org.revoke(&raced.agent_id).await.unwrap();
    assert_eq!(
        (stopped.status, stopped.signing_request),
        (AgentStatus::Revoked, None)
    );
    leases_run_out(&pool).await;
    let known = org.revoke(&raced.agent_id).await.unwrap();
    assert_eq!(known.status, AgentStatus::Revoked);
    assert_eq!(known.signing_request.unwrap().purpose, Purpose::RevokeAgent);
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn agt_09_what_the_organisation_registered_is_what_admission_and_the_ledger_see(
    pool: PgPool,
) {
    let org = Org::new(&pool).await;
    let agent = org.active_agent(7).await;
    let cc = Instrument::new(
        PartyId::new(DSO).unwrap(),
        InstrumentId::new("Amulet").unwrap(),
        Decimals::DAML_DECIMAL,
    )
    .unwrap();
    org.rail.fund(&org.party, &cc, lg_testkit::db::cc(100));
    let admission = lg_engine::admission::Admission::new(pool.clone(), org.rail.clone(), vec![]);
    let sign = |amount: &str, receiver: &str, nonce: u64| {
        use lg_core::canton_v3::*;
        let decimals = Decimals::DAML_DECIMAL;
        let expiry = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_micros()
            + 240_000_000;
        let fields = PaymentFields {
            sender: PartyId::new(org.party.as_str()).unwrap(),
            provider: PartyId::new("c8-validator::1220c8").unwrap(),
            registration_id: RegistrationId::new(agent.registration_id.as_str()).unwrap(),
            receiver: PartyId::new(receiver).unwrap(),
            amount: lg_core::PositiveAmount::new(lg_core::Amount::parse(amount, decimals).unwrap())
                .unwrap(),
            instrument: cc.clone(),
            fees: SignedFees::NONE,
            nonce: Nonce::new(nonce).unwrap(),
            expiry: ExpiryMicros::new(i64::try_from(expiry).unwrap()).unwrap(),
            memo: Memo::new("report").unwrap(),
        };
        let signature = TestAgentKey::from_index(7).sign(canonical_message(&fields).as_bytes());
        lg_engine::agent_api::SubmittedPayment {
            payment_id: lg_core::PaymentId::parse(&format!(
                "pay_{}",
                lg_store::Uuid::from_u128(u128::from(nonce) + expiry)
            ))
            .unwrap(),
            rail: "canton".to_owned(),
            payment: lg_engine::agent_api::CantonPayment {
                sender: org.party.clone(),
                provider: "c8-validator::1220c8".to_owned(),
                registration_id: agent.registration_id.clone(),
                receiver: receiver.to_owned(),
                amount: amount.to_owned(),
                instrument_admin: DSO.to_owned(),
                instrument_id: "Amulet".to_owned(),
                fees: vec![],
                nonce,
                expiry_micros: u64::try_from(expiry).unwrap(),
                memo: "report".to_owned(),
            },
            signature: signature.to_der_hex(),
        }
    };

    let paid = admission
        .submit_payment(sign("12.5", "vendor-b::1220bb", 0))
        .await
        .unwrap();
    assert_eq!((paid.reason, paid.next_nonce), (None, Some(1)));
    let worker = lg_engine::payments::Payments::new(
        pool.clone(),
        org.rail.clone(),
        lg_engine::payments::Settings::default(),
    );
    assert_eq!(worker.send_due().await.unwrap().done, 1);
    assert_eq!(org.rail.executed().len(), 1);
    let budget = &org
        .engine
        .budgets(&org.owner, &agent.agent_id)
        .await
        .unwrap()[0];
    assert_eq!(
        (budget.used_last_24h.as_str(), budget.left_now.as_str()),
        ("12.5", "487.5")
    );

    // Revoked: the next one is refused at once, before the ledger knows.
    org.revoke(&agent.agent_id).await.unwrap();
    let after = admission
        .submit_payment(sign("1", "vendor-b::1220bb", 1))
        .await
        .unwrap();
    assert_eq!(after.reason, Some(Reason::AgentRevoked));
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn acc_03_deposits_are_signed_for_once_and_asked_for_again_only_when_nothing_waits(
    pool: PgPool,
) {
    let org = Org::new(&pool).await;
    let ask = || org.engine.accept_deposits(&org.owner, &org.account_id);
    let conflict = |answer: Result<SigningRequestView, OrgError>| {
        assert!(matches!(answer, Err(OrgError::Conflict(_))), "{answer:?}");
    };
    let member = Caller {
        role: Role::Member,
        ..org.owner.clone()
    };
    assert_eq!(
        org.engine.accept_deposits(&member, &org.account_id).await,
        Err(OrgError::Forbidden)
    );

    let request = ask().await.unwrap();
    assert_eq!(
        (request.purpose, request.status),
        (Purpose::AcceptDeposits, RequestStatus::AwaitingSignature)
    );
    conflict(ask().await);
    // The account shows it, so the organisation finds it again.
    let account = org
        .engine
        .rail_account(&org.owner, &org.account_id)
        .await
        .unwrap();
    assert_eq!(account.signing_request.as_ref(), Some(&request));
    assert!(!account.accepts_deposits);

    // Refused by the ledger: ask again.
    org.ledger.will(Opening::Refuses("not now".to_owned()));
    assert_eq!(
        org.sign(&request).await.unwrap().status,
        RequestStatus::Failed
    );
    org.ledger.will(Opening::Allocates);
    let second = ask().await.unwrap();
    assert_eq!(
        org.sign(&second).await.unwrap().status,
        RequestStatus::Confirmed
    );

    // Signed, and the provider hasn't accepted yet: nothing more to sign.
    conflict(ask().await);
    let waiting = org
        .engine
        .rail_account(&org.owner, &org.account_id)
        .await
        .unwrap();
    assert!(!waiting.accepts_deposits && waiting.signing_request.is_none());

    org.ledger.accept_deposits_of(&org.party);
    let accepted = org
        .engine
        .rail_account(&org.owner, &org.account_id)
        .await
        .unwrap();
    assert!(accepted.accepts_deposits);
    conflict(ask().await);
}
