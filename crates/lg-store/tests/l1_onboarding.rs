//! L1: the onboarding tables (migration 0003) against a real Postgres 18. What a signing
//! request asks never changes and its signature is written once (SGN-06); an API key is
//! found by its HMAC only while it is live (KEY-02). Start the database first:
//! `docker compose -f dev/compose.yml up -d --wait` (`dev/README.md`).

#![allow(clippy::unwrap_used, missing_docs)]

use std::time::Duration;

use lg_store::api_keys::{self, NewApiKey};
use lg_store::signing_requests::{self, NewSigningRequest, Purpose, RequestStatus};
use lg_store::{Rule, StoreError};
use lg_testkit::db::{self, World};
use sqlx::PgPool;

const HASH: [u8; 34] = [0x12; 34];

fn new_request<'a>(world: &World, content: &'a [String], ttl: Duration) -> NewSigningRequest<'a> {
    NewSigningRequest {
        organisation: world.organisation,
        rail_account: world.rail_account,
        agent: None,
        purpose: Purpose::OpenAccount,
        party_id: "lg-0a1b::1220aa",
        summary: "Create the party.",
        hash: &HASH,
        content,
        hashing_scheme_version: None,
        ttl,
    }
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn sgn_06_what_a_signing_request_asks_never_changes_and_its_signature_is_written_once(
    pool: PgPool,
) {
    let world = db::world(&pool).await;
    let stranger = db::world(&pool).await;
    let content = vec!["dG9wMQ==".to_owned(), "dG9wMg==".to_owned()];
    let mut tx = pool.begin().await.unwrap();
    let id = signing_requests::create(
        &mut tx,
        &new_request(&world, &content, Duration::from_secs(600)),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let mut conn = pool.acquire().await.unwrap();
    let stored = signing_requests::get(&mut conn, world.organisation, id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (stored.purpose, stored.status),
        (Purpose::OpenAccount, RequestStatus::AwaitingSignature)
    );
    assert_eq!(
        (stored.content, stored.hash),
        (content.clone(), HASH.to_vec())
    );
    assert!(stored.expires_at.ends_with('Z'));
    assert!(
        signing_requests::get(&mut conn, stranger.organisation, id)
            .await
            .unwrap()
            .is_none()
    );

    // Nothing asked may change, and nothing is deleted.
    for sql in [
        "UPDATE signing_requests SET summary = 'Something else.'",
        "UPDATE signing_requests SET hash = hash",
        "DELETE FROM signing_requests",
    ] {
        let refused = sqlx::query(sql)
            .execute(&pool)
            .await
            .map_err(StoreError::from)
            .unwrap_err();
        assert!(
            matches!(
                refused,
                StoreError::Refused {
                    rule: Rule::Immutable,
                    ..
                }
            ) && refused.refused_by("signing_requests_content_fixed"),
            "{sql}: {refused:?}"
        );
    }

    // The signature is written once.
    let signature = [9u8; 64];
    assert!(
        signing_requests::record_signature(&mut conn, world.organisation, id, &signature)
            .await
            .unwrap()
    );
    assert!(
        !signing_requests::record_signature(&mut conn, world.organisation, id, &[8u8; 64])
            .await
            .unwrap()
    );
    let refused = sqlx::query("UPDATE signing_requests SET signature = $1")
        .bind(vec![7u8; 64])
        .execute(&pool)
        .await
        .map_err(StoreError::from)
        .unwrap_err();
    assert!(
        refused.refused_by("signing_requests_signature_once"),
        "{refused:?}"
    );
    let stored = signing_requests::get(&mut conn, world.organisation, id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.signature, Some(signature.to_vec()));

    // Unsigned past its expiry, a request is expired.
    let mut tx = pool.begin().await.unwrap();
    let late = signing_requests::create(&mut tx, &new_request(&world, &content, Duration::ZERO))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    let late = signing_requests::get(&mut conn, world.organisation, late)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(late.status, RequestStatus::Expired);
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn key_02_an_api_key_is_found_by_its_hmac_only_while_it_is_live(pool: PgPool) {
    let world = db::world(&pool).await;
    let mut conn = pool.acquire().await.unwrap();
    let hmac = [0xab; 32];
    let key = NewApiKey {
        organisation: world.organisation,
        mode: "live",
        key_hmac: &hmac,
        pepper_version: 1,
        label: "ci",
    };
    let id = api_keys::insert(&mut conn, &key).await.unwrap();
    let live = api_keys::find_live(&mut conn, &hmac)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (live.id, live.organisation, live.mode.as_str()),
        (id, world.organisation, "live")
    );
    assert!(
        api_keys::find_live(&mut conn, &[0xcd; 32])
            .await
            .unwrap()
            .is_none()
    );

    assert!(api_keys::revoke(&mut conn, id).await.unwrap());
    assert!(!api_keys::revoke(&mut conn, id).await.unwrap());
    assert!(
        api_keys::find_live(&mut conn, &hmac)
            .await
            .unwrap()
            .is_none()
    );
}
