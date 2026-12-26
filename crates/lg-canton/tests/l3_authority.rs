//! Opening an organisation's account against a mock participant (level L3): the real
//! HTTP stack, with Canton's field names as the pinned spec has them
//! (`third_party/canton/openapi.yaml`).

#![allow(clippy::unwrap_used, missing_docs)]

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use lg_canton::{Canton, Client, HttpTransport, JitterSleeper, StaticToken, Timeouts};
use lg_core::OrganisationKey;
use lg_rail::{AccountRequest, Authority, Ledger, LedgerPosition, Proposal, RetryPolicy};
use serde_json::json;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const SYNCHRONIZER: &str = "global-domain::1220sync";
const FINGERPRINT: &str = "1220aa";
const PARTY: &str = "lg-0a1b2c3d::1220aa";

fn authority(url: &str) -> Canton<HttpTransport, StaticToken, JitterSleeper> {
    let transport = HttpTransport::new(url, Timeouts::DEFAULT).unwrap();
    let client = Client::new(transport, StaticToken::new("tok-static"), JitterSleeper);
    Canton::new(client, SYNCHRONIZER).with_retries(
        RetryPolicy::new(3, Duration::from_millis(1), Duration::from_millis(5)).unwrap(),
    )
}

fn key() -> OrganisationKey {
    // The Ed25519 public key of the all-sevens seed: any valid point will do.
    OrganisationKey::from_hex("ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c")
        .unwrap()
}

fn proposal() -> Proposal {
    Proposal {
        ledger_ref: PARTY.to_owned(),
        hash: vec![0x12, 0x20, 0xaa],
        content: vec!["dG9wMQ==".to_owned(), "dG9wMg==".to_owned()],
        hashing_scheme: None,
        summary: "Create it.".to_owned(),
    }
}

#[tokio::test]
async fn acc_01_opening_asks_the_ledger_for_the_topology_of_the_organisations_key() {
    let ledger = MockServer::start().await;
    let key = key();
    Mock::given(method("POST"))
        .and(path("/v2/parties/external/generate-topology"))
        .and(body_partial_json(json!({
            "synchronizer": SYNCHRONIZER,
            "partyHint": "lg-0a1b2c3d",
            "publicKey": {
                "format": "CRYPTO_KEY_FORMAT_DER_X509_SUBJECT_PUBLIC_KEY_INFO",
                "keyData": BASE64.encode(key.to_spki_der()),
                "keySpec": "SIGNING_KEY_SPEC_EC_CURVE25519",
            },
            "localParticipantObservationOnly": false,
            "confirmationThreshold": 1,
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "partyId": PARTY,
            "publicKeyFingerprint": FINGERPRINT,
            "topologyTransactions": ["dG9wMQ==", "dG9wMg=="],
            "multiHash": "EiCq",
        })))
        .expect(1)
        .mount(&ledger)
        .await;

    let request = AccountRequest {
        hint: "lg-0a1b2c3d".to_owned(),
        key,
    };
    let proposal = authority(&ledger.uri())
        .propose_account(&request)
        .await
        .unwrap();
    assert_eq!(proposal.ledger_ref, PARTY);
    assert_eq!(proposal.hash, vec![0x12, 0x20, 0xaa]);
    assert_eq!(proposal.content, vec!["dG9wMQ==", "dG9wMg=="]);
}

#[tokio::test]
async fn acc_01_a_party_id_not_ending_with_the_keys_fingerprint_is_never_offered() {
    let ledger = MockServer::start().await;
    Mock::given(path("/v2/parties/external/generate-topology"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "partyId": "lg-0a1b2c3d::1220bb",
            "publicKeyFingerprint": FINGERPRINT,
            "topologyTransactions": ["dG9wMQ=="],
            "multiHash": "EiCq",
        })))
        .mount(&ledger)
        .await;
    let request = AccountRequest {
        hint: "lg-0a1b2c3d".to_owned(),
        key: key(),
    };
    let refused = authority(&ledger.uri())
        .propose_account(&request)
        .await
        .unwrap_err();
    assert!(refused.nothing_happened());
}

#[tokio::test]
async fn acc_02_allocation_sends_the_signed_topology_once_and_succeeds() {
    let ledger = MockServer::start().await;
    let signature = [5u8; 64];
    Mock::given(method("POST"))
        .and(path("/v2/parties/external/allocate"))
        .and(body_partial_json(json!({
            "synchronizer": SYNCHRONIZER,
            "onboardingTransactions": [{"transaction": "dG9wMQ=="}, {"transaction": "dG9wMg=="}],
            "multiHashSignatures": [{
                "format": "SIGNATURE_FORMAT_RAW",
                "signature": BASE64.encode(signature),
                "signedBy": FINGERPRINT,
                "signingAlgorithmSpec": "SIGNING_ALGORITHM_SPEC_ED25519",
            }],
            "identityProviderId": "",
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"partyId": PARTY})))
        .expect(1)
        .mount(&ledger)
        .await;
    authority(&ledger.uri())
        .open_account(&proposal(), &signature)
        .await
        .unwrap();
}

#[tokio::test]
async fn acc_02_a_409_or_a_lost_answer_counts_as_success_once_the_party_is_visible() {
    for answer in [ResponseTemplate::new(409), ResponseTemplate::new(503)] {
        let ledger = MockServer::start().await;
        Mock::given(path("/v2/parties/external/allocate"))
            .respond_with(answer)
            .mount(&ledger)
            .await;
        Mock::given(method("GET"))
            .and(path(format!("/v2/parties/{PARTY}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "partyDetails": [{"party": PARTY, "isLocal": true, "identityProviderId": ""}],
            })))
            .mount(&ledger)
            .await;
        authority(&ledger.uri())
            .open_account(&proposal(), &[5u8; 64])
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn acc_02_a_definite_refusal_with_no_party_is_reported_as_nothing_happened() {
    let ledger = MockServer::start().await;
    Mock::given(path("/v2/parties/external/allocate"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "code": "INVALID_ARGUMENT", "cause": "bad signature", "context": {}, "errorCategory": 8,
        })))
        .mount(&ledger)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/v2/parties/{PARTY}")))
        .respond_with(ResponseTemplate::new(404))
        .mount(&ledger)
        .await;
    let authority = authority(&ledger.uri());
    let refused = authority
        .open_account(&proposal(), &[5u8; 64])
        .await
        .unwrap_err();
    assert!(refused.nothing_happened());
    assert!(!authority.account_exists(PARTY).await.unwrap());
}

#[tokio::test]
async fn acc_02_the_ledger_position_is_read_before_anything_is_sent() {
    let ledger = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v2/state/ledger-end"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"offset": 42})))
        .mount(&ledger)
        .await;
    assert_eq!(
        authority(&ledger.uri()).position().await.unwrap(),
        LedgerPosition(42)
    );
}
