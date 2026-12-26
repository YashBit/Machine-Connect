//! The Canton side of the money path, as `lg-rail`'s [`Rail`] (BUILD_README §3.4 A3): an
//! organisation's delegations and holdings, and the grouped submission.
//!
//! Ported from wallet-backend:
//!
//! - `signed_batch/ledger.py` (`fetch_delegation_states`): C8's
//!   `SignedTransferDelegation` contracts, read by template.
//! - `ledger/methods/holdings.py` (`get_balance`): what a party holds, through the token
//!   standard's `Holding` interface; a locked holding can't be spent.
//! - `tx_types/transfer/signed_batch_gtwf.py` and `signed_batch/assembly.py`
//!   (`build_leg`): `TransferWithFee_ExecuteSignedGrouped`, submitted by the provider
//!   alone. Each leg carries the agent's signature, which the ledger checks.
//!
//! What changed:
//!
//! - The delegations are read as the organisation's party, not as the provider, so the
//!   read is that organisation's alone.
//! - The `TransferWithFee` contract is found on the ledger by its template and DSO, not
//!   pinned in a settings file.
//! - Any lock makes a holding unspendable, even an expired one: only the owner's own
//!   transaction could clear it.
//! - Every fee the agent signed goes to the provider, in the instrument it signed
//!   (wallet-backend also had a separate fee collector).
//! - Legs of one delegation chain on the ledger: the first spends that delegation's
//!   holdings and each later one the change. So every leg of a delegation names all the
//!   holdings its legs reserved, never just its own, or the change of the first would
//!   crowd them out.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use lg_core::canton_v3::{
    AgentSignature, Instrument, InstrumentId, PartyId, PaymentFields, SignedFee,
};
use lg_core::{Amount, Decimals};
use lg_rail::{
    Batch, Call, Committed, ContractRef, Delegation, Holding, LedgerError, LedgerPosition, Leg,
    Rail, RailId, RejectionKind, RetryPolicy, SignedPayment,
};
use serde_json::{Value, json};

use crate::client::{Request, Sleeper, TokenSource, Transport};
use crate::ledger::{Canton, Wanted, unreadable};
use crate::registry::{self, Route, Transfer};

/// C8's grant: one agent's key on one organisation's account.
pub(crate) const DELEGATION: &str =
    "#transfer-with-fee-v119:Cantor8.SignedBatch:SignedTransferDelegation";
/// C8's contract the provider submits batches through.
const TRANSFER_WITH_FEE: &str = "#transfer-with-fee-v119:Cantor8.TransferWithFee:TransferWithFee";
const EXECUTE_SIGNED_GROUPED: &str = "TransferWithFee_ExecuteSignedGrouped";
const HOLDING: &str = "#splice-api-token-holding-v1:Splice.Api.Token.HoldingV1:Holding";
const SUBMIT_AND_WAIT: &str = "/v2/commands/submit-and-wait";
/// Where a transfer carries its reason. The delegation refuses a transfer whose reason
/// isn't the memo the agent signed.
const REASON: &str = "splice.lfdecentralizedtrust.org/reason";
/// How long a submission may wait for its outcome (wallet-backend: 120 s).
pub(crate) const SUBMIT_TIMEOUT: Duration = Duration::from_secs(120);
/// How long the ledger refuses a repeat of a command. Longer than any submission stays in
/// doubt, so sending the same command again can't run it twice.
pub(crate) const DEDUPLICATION_SECONDS: u64 = 3_600;

/// The `TransferWithFee` contract, as a submission needs it.
struct TransferContract {
    id: String,
    template: Value,
    blob: Value,
}

impl<T: Transport, A: TokenSource, S: Sleeper> Canton<T, A, S> {
    /// The provider's `TransferWithFee` contract for our DSO, if there is one. The oldest,
    /// when there are several, so every submission uses the same one.
    async fn transfer_contract(&self) -> Result<Option<TransferContract>, LedgerError> {
        let found = self
            .active_contracts(
                &self.parties.provider,
                Wanted::Disclosable(TRANSFER_WITH_FEE),
            )
            .await?;
        Ok(found
            .into_iter()
            .filter(|created| {
                let argument = &created["createArgument"];
                argument["provider"] == self.parties.provider.as_str()
                    && argument["dso"] == self.parties.dso.as_str()
            })
            .min_by_key(|created| created["offset"].as_u64().unwrap_or(u64::MAX))
            .map(|created| TransferContract {
                id: created["contractId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                template: created["templateId"].clone(),
                blob: created["createdEventBlob"].clone(),
            }))
    }

    /// Makes sure the provider's `TransferWithFee` contract exists, creating it if not. An
    /// operator's step, once per network; C8's participant already has one. Answers with
    /// its contract id.
    pub async fn ensure_transfer_contract(&self) -> Result<String, LedgerError> {
        if let Some(contract) = self.transfer_contract().await? {
            return Ok(contract.id);
        }
        let provider = &self.parties.provider;
        let body = json!({
            "userId": self.parties.user_id,
            "commandId": format!("lg-setup-transfer-with-fee-{provider}"),
            "synchronizerId": self.synchronizer,
            "actAs": [provider],
            "readAs": [provider],
            "commands": [{"CreateCommand": {
                "templateId": TRANSFER_WITH_FEE,
                "createArguments": {
                    "provider": provider,
                    "dso": self.parties.dso,
                    "allowedInstruments": {"map": []},
                    "allowedBeneficiaryParties": [provider],
                    "optAllowList": null,
                },
            }}],
        });
        let request = Request::post(SUBMIT_AND_WAIT, body).with_timeout(SUBMIT_TIMEOUT);
        self.client
            .json(&request, Call::deduplicated_write(), &RetryPolicy::ONCE)
            .await?;
        self.transfer_contract()
            .await?
            .map(|contract| contract.id)
            .ok_or_else(|| unreadable("active contracts", "TransferWithFee contract"))
    }

    /// How to move `instrument` from `sender` to `receiver` now, from the instrument's own
    /// registry.
    async fn route(&self, transfer: &Transfer<'_>) -> Result<Route, LedgerError> {
        let admin = transfer.instrument.admin().as_str();
        let registry = self
            .registry
            .as_ref()
            .filter(|_| admin == self.parties.dso)
            .ok_or_else(|| {
                LedgerError::rejected(
                    RejectionKind::InvalidRequest,
                    format!("no transfer registry is configured for {admin}"),
                )
            })?;
        registry::route(registry, self.client.sleeper(), &self.retries, transfer).await
    }

    /// The command that executes `batch`, all legs or none.
    async fn grouped_command(&self, batch: &Batch) -> Result<Value, LedgerError> {
        let contract = self.transfer_contract().await?.ok_or_else(|| {
            LedgerError::rejected(
                RejectionKind::NotFound,
                "the provider has no TransferWithFee contract: run the setup command",
            )
        })?;
        let provider = self.parties.provider.as_str();
        let inputs = inputs_by_delegation(batch);
        // One route per receiver and instrument: a batch often pays the same few.
        let mut routes: HashMap<(String, Instrument), Route> = HashMap::new();
        let mut disclosed: BTreeMap<String, Value> = BTreeMap::new();
        let mut legs = Vec::with_capacity(batch.legs().len());
        for leg in batch.legs() {
            let SignedPayment::CantonV3 { fields, signature } = &leg.payment;
            if fields.provider.as_str() != provider {
                return Err(LedgerError::rejected(
                    RejectionKind::InvalidRequest,
                    "the payment names another provider",
                ));
            }
            let spends = &inputs[&leg.delegation];
            let mut needed = vec![(
                fields.receiver.as_str(),
                &fields.instrument,
                fields.amount.get(),
            )];
            needed.extend(
                fields
                    .fees
                    .as_slice()
                    .iter()
                    .map(|fee| (provider, &fee.instrument, fee.amount)),
            );
            for (receiver, instrument, amount) in needed {
                let key = (receiver.to_owned(), instrument.clone());
                if routes.contains_key(&key) {
                    continue;
                }
                let holdings = holdings_in(spends, instrument);
                let route = self
                    .route(&Transfer {
                        sender: fields.sender.as_str(),
                        receiver,
                        instrument,
                        amount,
                        inputs: &holdings,
                    })
                    .await?;
                for contract in &route.disclosed {
                    let id = contract["contractId"].as_str().unwrap_or_default();
                    disclosed.insert(id.to_owned(), contract.clone());
                }
                routes.insert(key, route);
            }
            legs.push(leg_argument(
                leg, fields, signature, provider, spends, &routes,
            )?);
        }
        disclosed.insert(
            contract.id.clone(),
            json!({
                "templateId": contract.template,
                "contractId": contract.id,
                "createdEventBlob": contract.blob,
                "synchronizerId": self.synchronizer,
            }),
        );
        Ok(json!({
            "userId": self.parties.user_id,
            "commandId": batch.id().as_str(),
            "synchronizerId": self.synchronizer,
            // Only the provider signs: each organisation's authority comes from its own
            // delegation, on the ledger. It is read as, so its holdings can be seen.
            "actAs": [provider],
            "readAs": [provider, batch.sender()],
            "disclosedContracts": disclosed.into_values().collect::<Vec<_>>(),
            "deduplicationPeriod": deduplication(),
            "commands": [{"ExerciseCommand": {
                "templateId": TRANSFER_WITH_FEE,
                "contractId": contract.id,
                "choice": EXECUTE_SIGNED_GROUPED,
                "choiceArgument": {"legs": legs, "featuredAppRightCid": null},
            }}],
        }))
    }
}

impl<T, A, S> Rail for Canton<T, A, S>
where
    T: Transport,
    A: TokenSource,
    S: Sleeper,
{
    fn id(&self) -> RailId {
        RailId::Canton
    }

    async fn delegations(&self, account: &str) -> Result<Vec<Delegation>, LedgerError> {
        let found = self
            .active_contracts(account, Wanted::Template(DELEGATION))
            .await?;
        found
            .iter()
            .filter(|created| {
                created["createArgument"]["user"] == account
                    && created["createArgument"]["provider"] == self.parties.provider.as_str()
            })
            .map(read_delegation)
            .collect()
    }

    async fn holdings(
        &self,
        account: &str,
        instruments: &[Instrument],
    ) -> Result<Vec<Holding>, LedgerError> {
        let found = self
            .active_contracts(account, Wanted::Interface(HOLDING))
            .await?;
        let mut holdings = Vec::new();
        for created in &found {
            let views = created["interfaceViews"].as_array();
            for view in views.into_iter().flatten() {
                if let Some(holding) =
                    read_holding(created, &view["viewValue"], account, instruments)?
                {
                    holdings.push(holding);
                }
            }
        }
        Ok(holdings)
    }

    async fn submit(&self, batch: &Batch) -> Result<Committed, LedgerError> {
        let command = self.grouped_command(batch).await?;
        let request = Request::post(SUBMIT_AND_WAIT, command).with_timeout(SUBMIT_TIMEOUT);
        // Once: after an unknown outcome the ledger says what became of it, not a repeat.
        let answer = self
            .client
            .json(&request, Call::deduplicated_write(), &RetryPolicy::ONCE)
            .await?;
        Self::read_committed(&answer)
    }
}

/// How long the ledger refuses the same command again.
pub(crate) fn deduplication() -> Value {
    json!({"DeduplicationDuration": {"value": {"seconds": DEDUPLICATION_SECONDS, "nanos": 0}}})
}

/// Every holding each delegation's legs reserved, without repeats, in leg order.
fn inputs_by_delegation(batch: &Batch) -> HashMap<ContractRef, Vec<Holding>> {
    let mut inputs: HashMap<ContractRef, Vec<Holding>> = HashMap::new();
    for leg in batch.legs() {
        let all = inputs.entry(leg.delegation.clone()).or_default();
        for holding in &leg.inputs {
            if !all.iter().any(|known| known.contract == holding.contract) {
                all.push(holding.clone());
            }
        }
    }
    inputs
}

fn holdings_in<'a>(holdings: &'a [Holding], instrument: &Instrument) -> Vec<&'a str> {
    holdings
        .iter()
        .filter(|holding| holding.instrument == *instrument)
        .map(|holding| holding.contract.as_str())
        .collect()
}

fn instrument_id(instrument: &Instrument) -> Value {
    json!({"admin": instrument.admin().as_str(), "id": instrument.id().as_str()})
}

fn decimal(amount: Amount, instrument: &Instrument) -> String {
    amount.to_plain_string(instrument.decimals())
}

/// One leg: the signed payment exactly as signed, and what executing it needs.
fn leg_argument(
    leg: &Leg,
    fields: &PaymentFields,
    signature: &AgentSignature,
    provider: &str,
    spends: &[Holding],
    routes: &HashMap<(String, Instrument), Route>,
) -> Result<Value, LedgerError> {
    let route = |receiver: &str, instrument: &Instrument| {
        routes
            .get(&(receiver.to_owned(), instrument.clone()))
            .ok_or_else(|| {
                LedgerError::rejected(RejectionKind::Other, "a transfer without its route")
            })
    };
    let main = route(fields.receiver.as_str(), &fields.instrument)?;
    let fees = fields
        .fees
        .as_slice()
        .iter()
        .map(|fee| {
            let route = route(provider, &fee.instrument)?;
            Ok(json!({
                "recipient": {"tag": "FeeToProvider", "value": {}},
                "amount": decimal(fee.amount, &fee.instrument),
                "instrumentId": instrument_id(&fee.instrument),
                "context": route.context,
                "markerStrategy": "FeeNoMarker",
                "optFactoryCid": route.factory,
                "optMeta": null,
            }))
        })
        .collect::<Result<Vec<Value>, LedgerError>>()?;
    // One input per instrument the leg moves; only the payment's needs a factory here,
    // since each fee names its own.
    let mut token_inputs = vec![json!({
        "instrumentId": instrument_id(&fields.instrument),
        "factoriesMap": [[fields.receiver.as_str(), main.factory]],
        "holdingCids": holdings_in(spends, &fields.instrument),
    })];
    for SignedFee { instrument, .. } in fields.fees.as_slice() {
        if *instrument != fields.instrument {
            token_inputs.push(json!({
                "instrumentId": instrument_id(instrument),
                "factoriesMap": [],
                "holdingCids": holdings_in(spends, instrument),
            }));
        }
    }
    Ok(json!({
        "delegationCid": leg.delegation.as_str(),
        "intent": {
            "receiver": fields.receiver.as_str(),
            "amount": decimal(fields.amount.get(), &fields.instrument),
            "instrumentId": instrument_id(&fields.instrument),
            "fees": fields.fees.as_slice().iter().map(|fee| json!({
                "instrumentId": instrument_id(&fee.instrument),
                "amount": decimal(fee.amount, &fee.instrument),
            })).collect::<Vec<_>>(),
            "nonce": fields.nonce.get().to_string(),
            "expiresAtMicros": fields.expiry.get().to_string(),
            "memo": fields.memo.as_str(),
        },
        "signature": signature.to_der_hex(),
        "choiceContext": main.context,
        "transferMeta": {"values": {REASON: fields.memo.as_str()}},
        "fees": fees,
        "tokenInputs": token_inputs,
        "beneficiaries": [],
        "additionalMarkers": "0",
    }))
}

fn read_delegation(created: &Value) -> Result<Delegation, LedgerError> {
    let argument = &created["createArgument"];
    let text = |value: &Value, field: &str| {
        value
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| unreadable("delegation", field))
    };
    Ok(Delegation {
        contract: ContractRef::new(text(&created["contractId"], "contractId")?)
            .map_err(|_| unreadable("delegation", "contractId"))?,
        registration_id: text(&argument["registrationId"], "registrationId")?,
        user: text(&argument["user"], "user")?,
        provider: text(&argument["provider"], "provider")?,
        agent_key: text(&argument["publicKey"], "publicKey")?,
        // Daml's Int is text in the JSON API.
        nonce: argument["nonce"]
            .as_str()
            .and_then(|nonce| nonce.parse().ok())
            .ok_or_else(|| unreadable("delegation", "nonce"))?,
        created_at: created["offset"].as_u64().map(LedgerPosition),
    })
}

/// A holding `account` can spend, in one of `instruments`; `None` for any other.
fn read_holding(
    created: &Value,
    view: &Value,
    account: &str,
    instruments: &[Instrument],
) -> Result<Option<Holding>, LedgerError> {
    if view["owner"] != account || !view["lock"].is_null() {
        return Ok(None);
    }
    let Some(instrument) = instruments.iter().find(|instrument| {
        view["instrumentId"]["admin"] == instrument.admin().as_str()
            && view["instrumentId"]["id"] == instrument.id().as_str()
    }) else {
        return Ok(None);
    };
    let amount = view["amount"]
        .as_str()
        .and_then(|amount| Amount::parse(amount, instrument.decimals()).ok())
        .ok_or_else(|| unreadable("holding", "amount"))?;
    let contract = created["contractId"]
        .as_str()
        .and_then(|id| ContractRef::new(id).ok())
        .ok_or_else(|| unreadable("holding", "contractId"))?;
    Ok(Some(Holding {
        contract,
        instrument: instrument.clone(),
        amount,
    }))
}

/// Canton Coin under this DSO: `Amulet`, 10 decimals.
pub fn canton_coin(dso: &str) -> Option<Instrument> {
    Instrument::new(
        PartyId::new(dso).ok()?,
        InstrumentId::new("Amulet").ok()?,
        Decimals::DAML_DECIMAL,
    )
    .ok()
}
