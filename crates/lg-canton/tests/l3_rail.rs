//! The money path against a mock participant and a mock transfer registry (level L3): the
//! real HTTP stack, with Canton's field names as the pinned spec has them
//! (`third_party/canton/openapi.yaml`) and C8's as its DAR has them (`third_party/c8`).

#![allow(clippy::unwrap_used, missing_docs)]

use std::time::Duration;

use lg_canton::{Canton, Client, HttpTransport, JitterSleeper, Parties, StaticToken, Timeouts};
use lg_core::canton_v3::{
    ExpiryMicros, Instrument, Memo, Nonce, PartyId, PaymentFields, RegistrationId, SignedFee,
    SignedFees, canonical_message,
};
use lg_core::{Amount, Decimals, PositiveAmount};
use lg_rail::{
    Action, Authority, Batch, BatchId, ContractRef, Holding, IntentRef, Ledger, LedgerPosition,
    Leg, Outcome, Rail, RejectionKind, RetryPolicy, SignedPayment,
};
use lg_testkit::TestAgentKey;
use serde_json::{Value, json};
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const SYNCHRONIZER: &str = "global-domain::1220sync";
const DSO: &str = "DSO::1220dso";
const PROVIDER: &str = "c8-validator::1220c8";
const FIRM: &str = "lg-firm::1220aa";
const VENDOR: &str = "vendor::1220bb";
const COMMAND: &str = "0190b1a2-0000-7000-8000-0000000000e1";
const DELEGATION: &str = "#transfer-with-fee-v119:Cantor8.SignedBatch:SignedTransferDelegation";
const TRANSFER_WITH_FEE: &str = "#transfer-with-fee-v119:Cantor8.TransferWithFee:TransferWithFee";

/// A participant whose ledger is at 42, and the DSO's Scan.
struct Network {
    participant: MockServer,
    scan: MockServer,
}

impl Network {
    async fn start() -> Network {
        let network = Network {
            participant: MockServer::start().await,
            scan: MockServer::start().await,
        };
        Mock::given(method("GET"))
            .and(path("/v2/state/ledger-end"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"offset": 42})))
            .mount(&network.participant)
            .await;
        network
    }

    fn canton(&self) -> Canton<HttpTransport, StaticToken, JitterSleeper> {
        let transport = |url: String| HttpTransport::new(url, Timeouts::DEFAULT).unwrap();
        let token = StaticToken::new("tok-static");
        Canton::new(
            Client::new(transport(self.participant.uri()), token, JitterSleeper),
            SYNCHRONIZER,
        )
        .with_parties(Parties {
            provider: PROVIDER.to_owned(),
            dso: DSO.to_owned(),
            user_id: "liquid-gate".to_owned(),
        })
        .with_registry(transport(self.scan.uri()))
        .with_retries(
            RetryPolicy::new(2, Duration::from_millis(1), Duration::from_millis(2)).unwrap(),
        )
    }

    /// `party`'s active contracts of `template` (or interface).
    async fn holds(&self, party: &str, template: &str, created: Vec<Value>) {
        let kind = if template.contains(":Holding") {
            json!({"InterfaceFilter": {"value": {"interfaceId": template}}})
        } else {
            json!({"TemplateFilter": {"value": {"templateId": template}}})
        };
        let entries: Vec<Value> = created
            .into_iter()
            .map(|event| {
                json!({"workflowId": "", "contractEntry": {"JsActiveContract": {
                    "createdEvent": event, "synchronizerId": SYNCHRONIZER,
                    "reassignmentCounter": 0}}})
            })
            .collect();
        Mock::given(method("POST"))
            .and(path("/v2/state/active-contracts"))
            .and(body_partial_json(json!({
                "activeAtOffset": 42,
                "eventFormat": {"filtersByParty": {
                    party: {"cumulative": [{"identifierFilter": kind}]}}},
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(entries))
            .mount(&self.participant)
            .await;
    }

    /// Scan's answer about any transfer.
    async fn transfers_are(&self, kind: &str) {
        Mock::given(method("POST"))
            .and(path("/registry/transfer-instruction/v1/transfer-factory"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "factoryId": "00factory",
                "transferKind": kind,
                "choiceContext": {
                    "choiceContextData": {"values": {"amulet-rules": {
                        "tag": "AV_ContractId", "value": "00rules"}}},
                    "disclosedContracts": [{
                        "templateId": "amulet:AmuletRules", "contractId": "00rules",
                        "createdEventBlob": "cnVsZXM=", "synchronizerId": SYNCHRONIZER,
                        "debugPackageName": "splice-amulet"}],
                },
            })))
            .mount(&self.scan)
            .await;
    }

    async fn sent(&self, route: &str) -> Vec<Value> {
        let requests = self.participant.received_requests().await.unwrap();
        requests
            .iter()
            .filter(|request| request.url.path() == route)
            .map(|request| request.body_json().unwrap())
            .collect()
    }
}

fn cc() -> Instrument {
    lg_canton::canton_coin(DSO).unwrap()
}

fn amount(text: &str) -> Amount {
    Amount::parse(text, Decimals::DAML_DECIMAL).unwrap()
}

fn transfer_with_fee(id: &str, offset: u64, dso: &str) -> Value {
    json!({
        "contractId": id, "templateId": "d3b9:Cantor8.TransferWithFee:TransferWithFee",
        "createdEventBlob": "dHdm", "offset": offset,
        "createArgument": {"provider": PROVIDER, "dso": dso},
    })
}

fn delegation(id: &str, registration: &str, user: &str, provider: &str) -> Value {
    json!({
        "contractId": id, "templateId": "d3b9:Cantor8.SignedBatch:SignedTransferDelegation",
        "offset": 40,
        "createArgument": {"user": user, "provider": provider, "publicKey": "3056",
            "registrationId": registration, "nonce": "7"},
    })
}

fn holding(id: &str, owner: &str, instrument: &str, amount: &str, lock: Value) -> Value {
    json!({
        "contractId": id, "templateId": "x:Splice.Amulet:Amulet", "offset": 41,
        "createArgument": {},
        "interfaceViews": [{"interfaceId": "Holding", "viewStatus": {"code": 0}, "viewValue": {
            "owner": owner, "instrumentId": {"admin": DSO, "id": instrument},
            "amount": amount, "lock": lock, "meta": {"values": {}}}}],
    })
}

fn leg(nonce: u64, whole: &str, fee: Option<&str>, inputs: &[&str]) -> Leg {
    let fields = PaymentFields {
        sender: PartyId::new(FIRM).unwrap(),
        provider: PartyId::new(PROVIDER).unwrap(),
        registration_id: RegistrationId::new("reg-1").unwrap(),
        receiver: PartyId::new(VENDOR).unwrap(),
        amount: PositiveAmount::new(amount(whole)).unwrap(),
        instrument: cc(),
        fees: SignedFees::new(
            fee.into_iter()
                .map(|fee| SignedFee {
                    instrument: cc(),
                    amount: amount(fee),
                })
                .collect(),
        )
        .unwrap(),
        nonce: Nonce::new(nonce).unwrap(),
        expiry: ExpiryMicros::new(1_798_290_000_000_000).unwrap(),
        memo: Memo::new(format!("invoice {nonce}")).unwrap(),
    };
    let signature = TestAgentKey::from_index(7).sign(canonical_message(&fields).as_bytes());
    Leg {
        intent: IntentRef::new(format!("intent-{nonce}")).unwrap(),
        delegation: ContractRef::new("00delegation").unwrap(),
        payment: SignedPayment::CantonV3 { fields, signature },
        inputs: inputs
            .iter()
            .map(|id| Holding {
                contract: ContractRef::new(*id).unwrap(),
                instrument: cc(),
                amount: amount("50"),
            })
            .collect(),
    }
}

fn batch(legs: Vec<Leg>) -> Batch {
    Batch::new(BatchId::new(COMMAND).unwrap(), legs).unwrap()
}

#[tokio::test]
async fn rgy_02_an_organisations_delegations_and_spendable_holdings_are_read_as_its_own_party() {
    let network = Network::start().await;
    network
        .holds(
            FIRM,
            DELEGATION,
            vec![
                delegation("00d1", "reg-1", FIRM, PROVIDER),
                delegation("00d2", "reg-2", FIRM, "someone-else::1220"),
                delegation("00d3", "reg-3", "another-firm::1220", PROVIDER),
            ],
        )
        .await;
    let locked = json!({"holders": [DSO], "expiresAt": "2020-01-01T00:00:00Z"});
    network
        .holds(
            FIRM,
            "#splice-api-token-holding-v1:Splice.Api.Token.HoldingV1:Holding",
            vec![
                holding("00h1", FIRM, "Amulet", "12.5000000000", Value::Null),
                holding("00h2", FIRM, "Amulet", "9.0", locked),
                holding("00h3", VENDOR, "Amulet", "9.0", Value::Null),
                holding("00h4", FIRM, "OtherToken", "9.0", Value::Null),
            ],
        )
        .await;
    let canton = network.canton();

    let delegations = canton.delegations(FIRM).await.unwrap();
    let [only] = delegations.as_slice() else {
        panic!("{delegations:?}")
    };
    assert_eq!((only.contract.as_str(), only.nonce), ("00d1", 7));
    assert_eq!(only.created_at, Some(LedgerPosition(40)));

    let holdings = canton.holdings(FIRM, &[cc()]).await.unwrap();
    let [only] = holdings.as_slice() else {
        panic!("{holdings:?}")
    };
    assert_eq!(
        (only.contract.as_str(), only.amount),
        ("00h1", amount("12.5"))
    );
}

#[tokio::test]
async fn rgy_03_a_batch_is_one_command_by_the_provider_carrying_what_each_agent_signed() {
    let network = Network::start().await;
    network
        .holds(
            PROVIDER,
            TRANSFER_WITH_FEE,
            vec![
                transfer_with_fee("00newer", 30, DSO),
                transfer_with_fee("00twf", 20, DSO),
                transfer_with_fee("00older", 10, "another-dso::1220"),
            ],
        )
        .await;
    network.transfers_are("direct").await;
    Mock::given(method("POST"))
        .and(path("/v2/commands/submit-and-wait"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"updateId": "1220up", "completionOffset": 43})),
        )
        .expect(1)
        .mount(&network.participant)
        .await;

    let first = leg(7, "10", Some("0.1"), &["00h1"]);
    let SignedPayment::CantonV3 { signature, .. } = &first.payment;
    let signature = signature.to_der_hex();
    let legs = vec![first, leg(8, "2.5", Some("0.1"), &["00h2"])];
    let committed = network.canton().submit(&batch(legs)).await.unwrap();
    assert_eq!(committed.update_id, "1220up");
    assert_eq!(committed.position, Some(LedgerPosition(43)));

    let sent = network.sent("/v2/commands/submit-and-wait").await;
    let command = &sent[0];
    // The batch's own id: what the ledger deduplicates by and answers about later.
    assert_eq!(command["commandId"], COMMAND);
    assert_eq!(command["actAs"], json!([PROVIDER]));
    assert_eq!(command["readAs"], json!([PROVIDER, FIRM]));
    assert_eq!(command["synchronizerId"], SYNCHRONIZER);
    assert_eq!(
        command["deduplicationPeriod"],
        json!({"DeduplicationDuration": {"value": {"seconds": 3600, "nanos": 0}}})
    );
    let disclosed: Vec<&Value> = command["disclosedContracts"]
        .as_array()
        .unwrap()
        .iter()
        .collect();
    assert_eq!(disclosed.len(), 2, "the rules once, and our own contract");
    assert!(disclosed.iter().all(|c| c.as_object().unwrap().len() == 4));

    let exercise = &command["commands"][0]["ExerciseCommand"];
    assert_eq!(exercise["contractId"], "00twf", "the oldest of our DSO's");
    assert_eq!(exercise["choice"], "TransferWithFee_ExecuteSignedGrouped");
    let legs = exercise["choiceArgument"]["legs"].as_array().unwrap();
    assert_eq!(legs.len(), 2);
    assert_eq!(
        legs[0]["intent"],
        json!({
            "receiver": VENDOR, "amount": "10",
            "instrumentId": {"admin": DSO, "id": "Amulet"},
            "fees": [{"instrumentId": {"admin": DSO, "id": "Amulet"}, "amount": "0.1"}],
            "nonce": "7", "expiresAtMicros": "1798290000000000", "memo": "invoice 7",
        })
    );
    assert_eq!(legs[0]["signature"], signature);
    assert_eq!(
        legs[0]["transferMeta"]["values"]["splice.lfdecentralizedtrust.org/reason"], "invoice 7",
        "the delegation refuses any other reason"
    );
    assert_eq!(legs[0]["fees"][0]["recipient"]["tag"], "FeeToProvider");
    for leg in legs {
        assert_eq!(leg["delegationCid"], "00delegation");
        assert_eq!(
            leg["tokenInputs"],
            json!([{
                "instrumentId": {"admin": DSO, "id": "Amulet"},
                "factoriesMap": [[VENDOR, "00factory"]],
                "holdingCids": ["00h1", "00h2"],
            }]),
            "legs of one delegation chain, so each names what all of them spend"
        );
    }

    // One question per receiver and instrument, and never with our ledger token.
    let asked = network.scan.received_requests().await.unwrap();
    assert_eq!(asked.len(), 2, "the vendor, and the provider for the fee");
    assert!(
        asked
            .iter()
            .all(|r| !r.headers.contains_key("authorization"))
    );
}

#[tokio::test]
async fn rgy_04_nothing_is_submitted_when_the_transfer_cant_be_made_directly() {
    // No preapproval: the registry offers a two-step transfer, which isn't a payment.
    let offered = Network::start().await;
    offered.transfers_are("offer").await;
    // The registry is away: it may be asked again.
    let away = Network::start().await;
    Mock::given(path("/registry/transfer-instruction/v1/transfer-factory"))
        .respond_with(ResponseTemplate::new(502))
        .mount(&away.scan)
        .await;
    // The setup command was never run.
    let not_set_up = Network::start().await;
    not_set_up
        .holds(PROVIDER, TRANSFER_WITH_FEE, Vec::new())
        .await;
    for (network, kind) in [
        (&offered, RejectionKind::LedgerRule),
        (&away, RejectionKind::Busy),
        (&not_set_up, RejectionKind::NotFound),
    ] {
        let ours = vec![transfer_with_fee("00twf", 20, DSO)];
        network.holds(PROVIDER, TRANSFER_WITH_FEE, ours).await;
        let refused = network
            .canton()
            .submit(&batch(vec![leg(7, "10", None, &["00h1"])]))
            .await
            .unwrap_err();
        assert_eq!(refused.rejection_kind(), Some(kind), "{refused}");
        assert!(
            network
                .sent("/v2/commands/submit-and-wait")
                .await
                .is_empty()
        );
    }
}

#[tokio::test]
async fn rgy_05_a_submission_is_sent_once_and_a_lost_answer_is_unknown() {
    for (answer, nothing_happened) in [
        (ResponseTemplate::new(500), false),
        (
            ResponseTemplate::new(200).set_body_json(json!({"updateId": ""})),
            false,
        ),
        (
            ResponseTemplate::new(400).set_body_json(json!({
                "code": "DAML_INTERPRETATION_ERROR", "cause": "Nonce mismatch", "context": {},
                "errorCategory": 9, "grpcCodeValue": 9})),
            true,
        ),
    ] {
        let network = Network::start().await;
        let ours = vec![transfer_with_fee("00twf", 20, DSO)];
        network.holds(PROVIDER, TRANSFER_WITH_FEE, ours).await;
        network.transfers_are("direct").await;
        Mock::given(path("/v2/commands/submit-and-wait"))
            .respond_with(answer)
            .expect(1)
            .mount(&network.participant)
            .await;
        let failed = network
            .canton()
            .submit(&batch(vec![leg(7, "10", None, &["00h1"])]))
            .await
            .unwrap_err();
        assert_eq!(failed.nothing_happened(), nothing_happened, "{failed}");
    }
}

fn completion(offset: u64, command: &str, code: i64, message: &str) -> Value {
    json!({"completionResponse": {"Completion": {"value": {
        "commandId": command, "offset": offset, "updateId": format!("1220up{offset}"),
        "status": {"code": code, "message": message, "details": []}}}}})
}

#[tokio::test]
async fn rgy_06_the_ledgers_completions_say_what_became_of_a_command() {
    let read = async |completions: Vec<Value>| {
        let network = Network::start().await;
        Mock::given(method("POST"))
            .and(path("/v2/commands/completions"))
            .and(body_partial_json(json!({
                "userId": "liquid-gate", "parties": [FIRM, PROVIDER], "beginExclusive": 41})))
            .respond_with(ResponseTemplate::new(200).set_body_json(completions))
            .mount(&network.participant)
            .await;
        network
            .canton()
            .outcome(COMMAND, FIRM, LedgerPosition(41))
            .await
            .unwrap()
    };
    let checkpoint = json!({"completionResponse": {"OffsetCheckpoint": {"value": {"offset": 60}}}});
    assert_eq!(read(vec![]).await, Outcome::Unseen);
    assert_eq!(
        read(vec![completion(50, "another", 0, ""), checkpoint]).await,
        Outcome::Unseen
    );
    let nonce = "DAML_FAILURE: UNHANDLED_EXCEPTION/Nonce mismatch";
    let Outcome::Rejected(why) = read(vec![completion(50, COMMAND, 9, nonce)]).await else {
        panic!("a definite rejection")
    };
    assert_eq!(why.rejection_kind(), Some(RejectionKind::LedgerRule));
    // A repeat refused as a duplicate, before or after, never hides the one that ran.
    let duplicate = || completion(52, COMMAND, 6, "DUPLICATE_COMMAND(10,0): already submitted");
    for found in [
        vec![completion(51, COMMAND, 0, ""), duplicate()],
        vec![
            completion(50, COMMAND, 9, nonce),
            completion(51, COMMAND, 0, ""),
        ],
    ] {
        let Outcome::Committed(committed) = read(found).await else {
            panic!("it ran")
        };
        assert_eq!(committed.update_id, "1220up51");
        assert_eq!(committed.position, Some(LedgerPosition(51)));
    }
    assert_eq!(read(vec![duplicate()]).await, Outcome::Unseen);
}

#[tokio::test]
async fn sgn_07_an_agents_grant_is_prepared_as_the_organisation_and_executed_as_it_was_signed() {
    let network = Network::start().await;
    Mock::given(method("POST"))
        .and(path("/v2/interactive-submission/prepare"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "preparedTransaction": "cHJlcGFyZWQ=",
            "preparedTransactionHash": "qqo=",
            "hashingSchemeVersion": "HASHING_SCHEME_VERSION_V2",
        })))
        .mount(&network.participant)
        .await;
    Mock::given(method("POST"))
        .and(path("/v2/interactive-submission/executeAndWait"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"updateId": "1220up", "completionOffset": 44})),
        )
        .expect(1)
        .mount(&network.participant)
        .await;
    let canton = network.canton();
    let grant = Action::RegisterAgent {
        name: "research-llm".to_owned(),
        registration_id: "reg-1".to_owned(),
        agent_key: "3056".to_owned(),
    };
    let proposal = canton.propose(COMMAND, FIRM, &grant).await.unwrap();
    assert_eq!(proposal.hash, vec![0xaa, 0xaa]);
    assert_eq!(proposal.ledger_ref, FIRM);

    let prepared = &network.sent("/v2/interactive-submission/prepare").await[0];
    assert_eq!(prepared["actAs"], json!([FIRM]), "the organisation alone");
    assert_eq!(prepared["commandId"], COMMAND);
    assert_eq!(
        prepared["commands"],
        json!([{"CreateCommand": {"templateId": DELEGATION, "createArguments": {
            "user": FIRM, "provider": PROVIDER, "publicKey": "3056",
            "registrationId": "reg-1", "nonce": "0"}}}])
    );

    let committed = canton.execute(COMMAND, &proposal, &[5; 64]).await.unwrap();
    assert_eq!(committed.position, Some(LedgerPosition(44)));
    let executed = &network
        .sent("/v2/interactive-submission/executeAndWait")
        .await[0];
    assert_eq!(executed["preparedTransaction"], "cHJlcGFyZWQ=");
    let signatures = &executed["partySignatures"]["signatures"][0];
    assert_eq!(signatures["party"], FIRM);
    assert_eq!(signatures["signatures"][0]["signedBy"], "1220aa");
}

#[tokio::test]
async fn sgn_07_deposits_and_revoking_are_prepared_the_same_way() {
    let network = Network::start().await;
    network
        .holds(
            FIRM,
            DELEGATION,
            vec![delegation("00d1", "reg-1", FIRM, PROVIDER)],
        )
        .await;
    network
        .holds(
            FIRM,
            "#splice-amulet:Splice.AmuletRules:TransferPreapproval",
            vec![json!({"contractId": "00pre", "offset": 41,
                "createArgument": {"receiver": FIRM, "provider": PROVIDER, "dso": DSO}})],
        )
        .await;
    Mock::given(path("/v2/interactive-submission/prepare"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "preparedTransaction": "cHJlcGFyZWQ=", "preparedTransactionHash": "qqo=",
            "hashingSchemeVersion": "HASHING_SCHEME_VERSION_V2"})))
        .mount(&network.participant)
        .await;
    let canton = network.canton();
    canton
        .propose(COMMAND, FIRM, &Action::AcceptDeposits)
        .await
        .unwrap();
    let revoke = |registration: &str| Action::RevokeAgent {
        name: "research-llm".to_owned(),
        registration_id: registration.to_owned(),
    };
    canton
        .propose(COMMAND, FIRM, &revoke("reg-1"))
        .await
        .unwrap();
    let gone = canton
        .propose(COMMAND, FIRM, &revoke("reg-9"))
        .await
        .unwrap_err();
    assert_eq!(gone.rejection_kind(), Some(RejectionKind::NotFound));

    let prepared = network.sent("/v2/interactive-submission/prepare").await;
    assert_eq!(prepared.len(), 2);
    assert_eq!(
        prepared[0]["commands"][0]["CreateCommand"]["createArguments"],
        json!({"receiver": FIRM, "provider": PROVIDER, "expectedDso": DSO})
    );
    assert_eq!(
        prepared[1]["commands"][0]["ExerciseCommand"],
        json!({"templateId": DELEGATION, "contractId": "00d1",
            "choice": "SignedTransferDelegation_Revoke", "choiceArgument": {}})
    );
    assert!(canton.accepts_deposits(FIRM).await.unwrap());
}
