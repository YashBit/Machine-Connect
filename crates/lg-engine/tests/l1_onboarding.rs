//! L1: onboarding's use cases against a real Postgres 18 and a scripted ledger
//! ([`FakeAuthority`]). Each test gets a fresh database (`#[sqlx::test]`). Start the
//! database first: `docker compose -f dev/compose.yml up -d --wait` (`dev/README.md`).

#![allow(clippy::unwrap_used, missing_docs)]

use std::time::Duration;

use lg_engine::admin;
use lg_engine::keys::{KeyMode, Pepper};
use lg_engine::onboarding::{Onboarding, Settings};
use lg_engine::organisation_api::{
    AccountStatus, Caller, OpenAccount, OrgError, OrganisationApi, Purpose, RequestStatus, Role,
    SigningContent, SigningRequestView,
};
use lg_store::ids::{OrganisationId, SubmissionId};
use lg_store::submissions::{self, Status};
use lg_store::{PgPool, Uuid};
use lg_testkit::{FakeAuthority, Opening, TestOrgKey};

const MINUTES: Duration = Duration::from_secs(600);
/// Longer than the tests' 300 ms lease, so a sender that held a submission has let go.
const LEASE_RUNS_OUT: Duration = Duration::from_millis(400);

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
        lease: Duration::from_millis(300),
        instance: "test-api".to_owned(),
    };
    Onboarding::new(pool.clone(), ledger.clone(), pepper(), settings)
}

/// A new organisation, and its owner as its API key authenticates.
async fn organisation(pool: &PgPool, engine: &Onboarding<FakeAuthority>, email: &str) -> Caller {
    let issued = admin::create_organisation(pool, &pepper(), "Acme Research", email, KeyMode::Test)
        .await
        .unwrap();
    engine.authenticate(&issued.api_key).await.unwrap()
}

fn open(key: &TestOrgKey) -> OpenAccount {
    OpenAccount {
        rail: "canton".to_owned(),
        public_key_hex: key.public_hex(),
    }
}

fn signature(key: &TestOrgKey, request: &SigningRequestView) -> String {
    key.sign_hex(&hex::decode(&request.hash_hex).unwrap())
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn org_01_an_admin_command_makes_the_organisation_its_owner_and_a_first_key_shown_once(
    pool: PgPool,
) {
    let issued = admin::create_organisation(
        &pool,
        &pepper(),
        "Acme Research",
        "Ops@Acme.example",
        KeyMode::Live,
    )
    .await
    .unwrap();
    assert!(issued.api_key.starts_with("lg_live_"));
    assert!(
        !format!("{issued:?}").contains(&issued.api_key),
        "never printed"
    );

    let (name, email, role): (String, String, String) = sqlx::query_as(
        "SELECT o.name, m.email, m.role FROM organisations o
         JOIN memberships m ON m.organisation_id = o.id WHERE o.id = $1::uuid",
    )
    .bind(&issued.organisation_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (name.as_str(), email.as_str(), role.as_str()),
        ("Acme Research", "ops@acme.example", "owner")
    );

    // Nothing is half-made: a bad email writes nothing at all.
    let refused =
        admin::create_organisation(&pool, &pepper(), "Other", "no-at-sign", KeyMode::Live).await;
    assert!(
        matches!(refused, Err(admin::AdminError::Invalid(_))),
        "{refused:?}"
    );
    let organisations: i64 = sqlx::query_scalar("SELECT count(*) FROM organisations")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(organisations, 1);
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn key_02_only_a_keys_hmac_is_stored_and_a_wrong_or_revoked_key_is_refused(pool: PgPool) {
    let ledger = FakeAuthority::new();
    let engine = engine(&pool, &ledger, MINUTES);
    let issued = admin::create_organisation(
        &pool,
        &pepper(),
        "Acme Research",
        "ops@acme.example",
        KeyMode::Live,
    )
    .await
    .unwrap();

    let stored: Vec<u8> = sqlx::query_scalar("SELECT key_hmac FROM api_keys WHERE id = $1::uuid")
        .bind(&issued.api_key_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(stored, pepper().hmac(&issued.api_key).unwrap().to_vec());

    let caller = engine.authenticate(&issued.api_key).await.unwrap();
    assert_eq!(
        (caller.organisation_id.as_str(), caller.role),
        (issued.organisation_id.as_str(), Role::Owner)
    );
    let unknown = format!("lg_live_{}", "0".repeat(64));
    assert_eq!(
        engine.authenticate(&unknown).await,
        Err(OrgError::Unauthenticated)
    );
    assert_eq!(
        engine.authenticate("eyJhbGciOi.a-person.token").await,
        Err(OrgError::Unauthenticated),
        "person tokens come with the website"
    );

    // Rotation: a second key, then the first revoked.
    let second = admin::create_api_key(
        &pool,
        &pepper(),
        &issued.organisation_id,
        "ci",
        KeyMode::Live,
    )
    .await
    .unwrap();
    assert!(
        admin::revoke_api_key(&pool, &issued.api_key_id)
            .await
            .unwrap()
    );
    assert!(
        !admin::revoke_api_key(&pool, &issued.api_key_id)
            .await
            .unwrap()
    );
    assert_eq!(
        engine.authenticate(&issued.api_key).await,
        Err(OrgError::Unauthenticated)
    );
    assert!(engine.authenticate(&second.api_key).await.is_ok());

    // Under another pepper the same key means nothing.
    let other = Onboarding::new(
        pool.clone(),
        ledger,
        Pepper::new(2, vec![7; 32]).unwrap(),
        Settings::default(),
    );
    assert_eq!(
        other.authenticate(&second.api_key).await,
        Err(OrgError::Unauthenticated)
    );
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn aut_01_a_member_reads_but_cant_open_an_account_or_sign(pool: PgPool) {
    let ledger = FakeAuthority::new();
    let engine = engine(&pool, &ledger, MINUTES);
    let owner = organisation(&pool, &engine, "ops@acme.example").await;
    let key = TestOrgKey::new(3);
    let account = engine.open_account(&owner, open(&key)).await.unwrap();
    let request = account.signing_request.clone().unwrap();

    let member = Caller {
        organisation_id: owner.organisation_id.clone(),
        role: Role::Member,
    };
    assert_eq!(
        engine
            .open_account(&member, open(&TestOrgKey::new(4)))
            .await,
        Err(OrgError::Forbidden)
    );
    assert_eq!(
        engine
            .sign(
                &member,
                &request.signing_request_id,
                &signature(&key, &request)
            )
            .await,
        Err(OrgError::Forbidden)
    );
    assert!(
        engine
            .rail_account(&member, &account.rail_account_id)
            .await
            .is_ok()
    );
    assert!(
        engine
            .signing_request(&member, &request.signing_request_id)
            .await
            .is_ok()
    );
    assert!(ledger.openings().is_empty());
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn sgn_01_a_request_carries_everything_to_be_signed_and_another_organisation_cant_see_it(
    pool: PgPool,
) {
    let ledger = FakeAuthority::new();
    let engine = engine(&pool, &ledger, MINUTES);
    let owner = organisation(&pool, &engine, "ops@acme.example").await;
    let key = TestOrgKey::new(3);
    let account = engine.open_account(&owner, open(&key)).await.unwrap();
    assert_eq!(account.status, AccountStatus::Pending);
    let request = account.signing_request.clone().unwrap();
    assert_eq!(
        (request.purpose, request.status),
        (Purpose::OpenAccount, RequestStatus::AwaitingSignature)
    );
    assert_eq!(Some(&request.party_id), account.party_id.as_ref());
    assert_eq!(
        request.hash_hex,
        format!("1220{}", key.public_hex()),
        "the ledger's hash, as given"
    );
    match &request.content {
        SigningContent::Topology { transactions_b64 } => assert_eq!(transactions_b64.len(), 2),
        other => panic!("a topology to sign, not {other:?}"),
    }
    assert!(request.expires_at.ends_with('Z') && !request.summary.is_empty());

    let stranger = organisation(&pool, &engine, "ops@other.example").await;
    let id = &request.signing_request_id;
    assert_eq!(
        engine.signing_request(&stranger, id).await,
        Err(OrgError::NotFound)
    );
    assert_eq!(
        engine
            .rail_account(&stranger, &account.rail_account_id)
            .await,
        Err(OrgError::NotFound)
    );
    assert_eq!(
        engine.sign(&stranger, id, &signature(&key, &request)).await,
        Err(OrgError::NotFound)
    );
    assert_eq!(
        engine.signing_request(&owner, "not-a-uuid").await,
        Err(OrgError::NotFound)
    );
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn sgn_02_a_signature_that_doesnt_verify_is_refused_and_nothing_is_sent(pool: PgPool) {
    let ledger = FakeAuthority::new();
    let engine = engine(&pool, &ledger, MINUTES);
    let owner = organisation(&pool, &engine, "ops@acme.example").await;
    let key = TestOrgKey::new(3);
    let request = engine
        .open_account(&owner, open(&key))
        .await
        .unwrap()
        .signing_request
        .unwrap();
    let id = &request.signing_request_id;

    let another_key = signature(&TestOrgKey::new(9), &request);
    let another_message = key.sign_hex(b"something else");
    for (bad, what) in [
        (another_key.as_str(), "another key"),
        (another_message.as_str(), "another message"),
        ("abcd", "malformed"),
    ] {
        let refused = engine.sign(&owner, id, bad).await;
        assert!(
            matches!(refused, Err(OrgError::Invalid(_))),
            "{what}: {refused:?}"
        );
    }
    assert!(ledger.openings().is_empty(), "nothing was sent");
    let unchanged = engine.signing_request(&owner, id).await.unwrap();
    assert_eq!(unchanged.status, RequestStatus::AwaitingSignature);
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn sgn_03_only_the_stored_topology_is_sent_written_ahead_and_a_request_is_signed_once(
    pool: PgPool,
) {
    let ledger = FakeAuthority::new();
    let engine = engine(&pool, &ledger, MINUTES);
    let owner = organisation(&pool, &engine, "ops@acme.example").await;
    let key = TestOrgKey::new(3);
    let account = engine.open_account(&owner, open(&key)).await.unwrap();
    let request = account.signing_request.unwrap();
    let id = &request.signing_request_id;
    let signed = signature(&key, &request);

    let confirmed = engine.sign(&owner, id, &signed).await.unwrap();
    assert_eq!(confirmed.status, RequestStatus::Confirmed);
    let sent = ledger.openings();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (sent[0].0.as_str(), hex::encode(sent[0].1)),
        (request.party_id.as_str(), signed.clone())
    );

    // Signed once: a second signature is a conflict, and nothing more is sent.
    assert!(matches!(
        engine.sign(&owner, id, &signed).await,
        Err(OrgError::Conflict(_))
    ));
    assert_eq!(ledger.openings().len(), 1);

    // Written ahead: the offset bound before anything was sent, and every move logged.
    let organisation = OrganisationId(Uuid::parse_str(&owner.organisation_id).unwrap());
    let submission = SubmissionId(Uuid::parse_str(id).unwrap());
    let mut conn = pool.acquire().await.unwrap();
    let moves: Vec<_> = submissions::history(&mut conn, organisation, submission)
        .await
        .unwrap()
        .into_iter()
        .map(|step| step.to)
        .collect();
    assert_eq!(
        moves,
        vec![
            Status::PrepareAllowed,
            Status::PrepareRecorded,
            Status::Preflight,
            Status::Confirmed
        ]
    );
    let bound: Option<i64> =
        sqlx::query_scalar("SELECT offset_lower_bound FROM submissions WHERE id = $1")
            .bind(submission.0)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(bound.is_some());

    let account = engine
        .rail_account(&owner, &account.rail_account_id)
        .await
        .unwrap();
    assert_eq!(
        (account.status, account.signing_request),
        (AccountStatus::Active, None)
    );
    assert!(
        matches!(
            engine.open_account(&owner, open(&TestOrgKey::new(4))).await,
            Err(OrgError::Conflict(_))
        ),
        "one live account per rail"
    );
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn sgn_03_an_expired_request_cant_be_signed_and_a_new_opening_replaces_it(pool: PgPool) {
    let ledger = FakeAuthority::new();
    let engine = engine(&pool, &ledger, Duration::ZERO);
    let owner = organisation(&pool, &engine, "ops@acme.example").await;
    let key = TestOrgKey::new(3);
    let first = engine.open_account(&owner, open(&key)).await.unwrap();
    // With a zero lifetime the request is already expired, so the account shows none.
    assert_eq!(first.signing_request, None);
    tokio::time::sleep(Duration::from_millis(20)).await;

    let mut conn = pool.acquire().await.unwrap();
    let organisation = OrganisationId(Uuid::parse_str(&owner.organisation_id).unwrap());
    let account_id = lg_store::ids::RailAccountId(Uuid::parse_str(&first.rail_account_id).unwrap());
    let request = lg_store::signing_requests::latest_for_account(
        &mut conn,
        organisation,
        account_id,
        Purpose::OpenAccount,
    )
    .await
    .unwrap()
    .unwrap();
    drop(conn);
    assert_eq!(request.status, RequestStatus::Expired);
    let id = request.id.0.to_string();
    let view = engine.signing_request(&owner, &id).await.unwrap();
    assert!(matches!(
        engine.sign(&owner, &id, &signature(&key, &view)).await,
        Err(OrgError::Conflict(_))
    ));

    // Opening again retires the stalled account and starts afresh.
    let second = engine.open_account(&owner, open(&key)).await.unwrap();
    assert_ne!(second.rail_account_id, first.rail_account_id);
    let first = engine
        .rail_account(&owner, &first.rail_account_id)
        .await
        .unwrap();
    assert_eq!(first.status, AccountStatus::Failed);
    assert_eq!(
        engine.signing_request(&owner, &id).await.unwrap().status,
        RequestStatus::Expired
    );
    assert!(ledger.openings().is_empty());
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn sgn_04_a_ledger_refusal_fails_the_request_and_the_account_and_a_new_one_can_be_opened(
    pool: PgPool,
) {
    let ledger = FakeAuthority::new();
    ledger.will(Opening::Refuses(
        "the topology's signature doesn't verify".to_owned(),
    ));
    let engine = engine(&pool, &ledger, MINUTES);
    let owner = organisation(&pool, &engine, "ops@acme.example").await;
    let key = TestOrgKey::new(3);
    let account = engine.open_account(&owner, open(&key)).await.unwrap();
    let request = account.signing_request.unwrap();

    let failed = engine
        .sign(
            &owner,
            &request.signing_request_id,
            &signature(&key, &request),
        )
        .await
        .unwrap();
    assert_eq!(failed.status, RequestStatus::Failed);
    assert!(failed.failure.unwrap().contains("doesn't verify"));
    let account = engine
        .rail_account(&owner, &account.rail_account_id)
        .await
        .unwrap();
    assert_eq!(account.status, AccountStatus::Failed);

    ledger.will(Opening::Allocates);
    let again = engine.open_account(&owner, open(&key)).await.unwrap();
    assert_eq!(again.status, AccountStatus::Pending);
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn acc_02_an_outcome_still_unknown_is_finished_on_the_next_read(pool: PgPool) {
    let ledger = FakeAuthority::new();
    let engine = engine(&pool, &ledger, MINUTES);
    let owner = organisation(&pool, &engine, "ops@acme.example").await;

    // The party was made, but the answer was lost: the next read finds it.
    ledger.will(Opening::LosesTheAnswer);
    let key = TestOrgKey::new(3);
    let account = engine.open_account(&owner, open(&key)).await.unwrap();
    let request = account.signing_request.unwrap();
    let sent = engine
        .sign(
            &owner,
            &request.signing_request_id,
            &signature(&key, &request),
        )
        .await
        .unwrap();
    assert_eq!(sent.status, RequestStatus::Submitted);
    assert_eq!(
        engine
            .rail_account(&owner, &account.rail_account_id)
            .await
            .unwrap()
            .status,
        AccountStatus::Pending,
        "the sender still holds it"
    );
    tokio::time::sleep(LEASE_RUNS_OUT).await;
    let account = engine
        .rail_account(&owner, &account.rail_account_id)
        .await
        .unwrap();
    assert_eq!(account.status, AccountStatus::Active);
    assert_eq!(
        ledger.openings().len(),
        1,
        "visible, so nothing was sent again"
    );

    // Nothing happened yet: the next read sends the same signed topology again.
    let other = organisation(&pool, &engine, "ops@other.example").await;
    ledger.will(Opening::Stalls);
    let key = TestOrgKey::new(5);
    let account = engine.open_account(&other, open(&key)).await.unwrap();
    let request = account.signing_request.unwrap();
    let signed = signature(&key, &request);
    engine
        .sign(&other, &request.signing_request_id, &signed)
        .await
        .unwrap();
    ledger.will(Opening::Allocates);
    tokio::time::sleep(LEASE_RUNS_OUT).await;
    let finished = engine
        .signing_request(&other, &request.signing_request_id)
        .await
        .unwrap();
    assert_eq!(finished.status, RequestStatus::Confirmed);
    let openings: Vec<_> = ledger
        .openings()
        .into_iter()
        .filter(|(party, _)| party == &request.party_id)
        .collect();
    assert_eq!(openings.len(), 2);
    assert_eq!(
        hex::encode(openings[1].1),
        signed,
        "the same signature, sent again"
    );
}
