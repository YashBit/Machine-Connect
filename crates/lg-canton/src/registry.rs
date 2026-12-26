//! Canton Coin's transfer registry: the token standard's off-ledger API, served by the
//! DSO's Scan (BUILD_README §3.4 A3.2).
//!
//! A transfer needs a *factory* contract and a *choice context* (the current rules and
//! round, and the receiver's preapproval), with the contracts it names disclosed to the
//! submitter. The registry gives all three for one sender, receiver and instrument.
//!
//! Ported from wallet-backend's `token_standard_api.py` (`get_transfer_factory_context`,
//! `prepare_transfer_choice_arguments`) and `registry_choice_context.py`. What changed:
//!
//! - **Only a direct transfer is accepted.** When the receiver has no preapproval, the
//!   registry offers a two-step transfer: the money is locked until the receiver accepts.
//!   Liquid Gate would call that payment settled when it isn't, so it is refused.
//! - Reading the registry never submits anything, so its failures are definite: busy when
//!   it can't answer (try again later), an invalid request when it refuses.
//! - Our ledger token is never sent to it.

use lg_core::Amount;
use lg_core::canton_v3::Instrument;
use lg_rail::{Call, LedgerError, RejectionKind, RetryPolicy, with_retries};
use serde_json::{Value, json};

use crate::client::{Request, Sleeper, Transport};
use crate::error::{from_http, from_transport};

const TRANSFER_FACTORY: &str = "/registry/transfer-instruction/v1/transfer-factory";

/// What the registry is asked about.
pub(crate) struct Transfer<'a> {
    pub sender: &'a str,
    pub receiver: &'a str,
    pub instrument: &'a Instrument,
    pub amount: Amount,
    pub inputs: &'a [&'a str],
}

/// How to make a transfer now.
#[derive(Debug, Clone)]
pub(crate) struct Route {
    /// The factory contract to exercise.
    pub factory: String,
    /// The choice context, as the registry gave it.
    pub context: Value,
    /// The contracts the submission must disclose.
    pub disclosed: Vec<Value>,
}

/// Asks the registry how to make `transfer`.
pub(crate) async fn route<T: Transport, S: Sleeper>(
    registry: &T,
    sleeper: &S,
    retries: &RetryPolicy,
    transfer: &Transfer<'_>,
) -> Result<Route, LedgerError> {
    let admin = transfer.instrument.admin().as_str();
    let body = json!({
        "choiceArguments": {
            "expectedAdmin": admin,
            "transfer": {
                "sender": transfer.sender,
                "receiver": transfer.receiver,
                "amount": transfer.amount.to_plain_string(transfer.instrument.decimals()),
                "instrumentId": {"admin": admin, "id": transfer.instrument.id().as_str()},
                "lock": null,
                // The registry reads neither time: the contract sets both when it runs.
                "requestedAt": "1970-01-01T00:00:00Z",
                "executeBefore": "9999-12-31T00:00:00Z",
                "inputHoldingCids": transfer.inputs,
                "meta": {"values": {}},
            },
            "extraArgs": {"context": {"values": {}}, "meta": {"values": {}}},
        },
        "excludeDebugFields": true,
    });
    let request = Request::post(TRANSFER_FACTORY, body);
    let answer = with_retries(
        retries,
        Call::read(),
        |_attempt| async {
            let response = registry
                .send(&request, &[])
                .await
                .map_err(|e| from_transport(e.failure, &e.detail))?;
            if response.is_success() {
                response.json()
            } else {
                Err(from_http(response.status, &response.text()))
            }
        },
        |ceiling| sleeper.sleep(ceiling),
    )
    .await
    .map_err(|error| {
        let kind = match error.rejection_kind() {
            None | Some(RejectionKind::Busy) => RejectionKind::Busy,
            Some(_) => RejectionKind::InvalidRequest,
        };
        LedgerError::rejected(kind, format!("the transfer registry: {}", error.detail()))
    })?;
    read(&answer, transfer.receiver)
}

fn read(answer: &Value, receiver: &str) -> Result<Route, LedgerError> {
    let unreadable = |field: &str| {
        LedgerError::rejected(
            RejectionKind::Other,
            format!("the transfer registry's answer has no readable {field}"),
        )
    };
    match answer["transferKind"].as_str() {
        Some("direct" | "self") => {}
        Some(other) => {
            return Err(LedgerError::rejected(
                RejectionKind::LedgerRule,
                format!("{receiver} doesn't accept direct deposits (transfer kind {other})"),
            ));
        }
        None => return Err(unreadable("transferKind")),
    }
    let factory = answer["factoryId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| unreadable("factoryId"))?;
    let context = &answer["choiceContext"];
    let data = &context["choiceContextData"];
    if !data.is_object() {
        return Err(unreadable("choiceContextData"));
    }
    let disclosed = context["disclosedContracts"]
        .as_array()
        .ok_or_else(|| unreadable("disclosedContracts"))?;
    Ok(Route {
        factory: factory.to_owned(),
        context: data.clone(),
        disclosed: disclosed.iter().map(disclosure).collect(),
    })
}

/// A disclosed contract with only the ledger's own fields: the registry may add debug
/// fields the participant doesn't know.
fn disclosure(contract: &Value) -> Value {
    json!({
        "templateId": contract["templateId"],
        "contractId": contract["contractId"],
        "createdEventBlob": contract["createdEventBlob"],
        "synchronizerId": contract["synchronizerId"],
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn answer(kind: &str) -> Value {
        json!({
            "factoryId": "00fac",
            "transferKind": kind,
            "choiceContext": {
                "choiceContextData": {"values": {"amulet-rules": {"tag": "AV_ContractId", "value": "00a"}}},
                "disclosedContracts": [{
                    "templateId": "t", "contractId": "00a", "createdEventBlob": "Yg==",
                    "synchronizerId": "sync::1220", "debugPayload": {"x": 1},
                }],
            },
        })
    }

    #[test]
    fn rgy_01_a_receiver_without_a_preapproval_is_refused_never_offered() {
        let route = read(&answer("direct"), "vendor").unwrap();
        assert_eq!(route.factory, "00fac");
        assert!(
            route.disclosed[0].get("debugPayload").is_none(),
            "only the ledger's own fields are sent on"
        );
        let refused = read(&answer("offer"), "vendor").unwrap_err();
        assert_eq!(refused.rejection_kind(), Some(RejectionKind::LedgerRule));
        for missing in ["factoryId", "transferKind", "choiceContext"] {
            let mut broken = answer("direct");
            broken.as_object_mut().unwrap().remove(missing);
            assert!(
                read(&broken, "vendor").unwrap_err().nothing_happened(),
                "{missing}"
            );
        }
    }
}
