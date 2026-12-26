//! [`Canton`]: one participant, seen as `lg-rail`'s [`Ledger`], [`lg_rail::Authority`]
//! (`crate::authority`) and [`lg_rail::Rail`] (`crate::rail`).
//!
//! This module holds what all three share: who we are on the ledger ([`Parties`]), the
//! ledger's position, an account's active contracts, and what became of a command.
//!
//! Ported from wallet-backend's `ledger_api/state.py` (the ledger end and the active
//! contracts) and `automation/tx_status_tracking` (completions from a recorded offset).
//! Changed: contracts are read by party and template, so one organisation's read never
//! grows with the others; and a completion list is read from the recorded offset for one
//! command, instead of following every completion.

use std::time::Duration;

use lg_rail::{
    Call, Committed, Ledger, LedgerError, LedgerPosition, Outcome, RejectionKind, RetryPolicy,
};
use serde_json::{Value, json};

use crate::client::{Client, Request, Sleeper, TokenSource, Transport};
use crate::error::from_completion;

const LEDGER_END: &str = "/v2/state/ledger-end";
const ACTIVE_CONTRACTS: &str = "/v2/state/active-contracts";
const COMPLETIONS: &str = "/v2/commands/completions";
/// How long the participant waits for another completion before it answers with what it
/// has.
const COMPLETIONS_IDLE_MS: u64 = 1_000;
/// How many completions to read at a time: below the JSON API's own limit of 200.
const COMPLETIONS_PAGE: usize = 100;

/// Who Liquid Gate is on this ledger, and whose token rules it follows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Parties {
    /// The provider: the party that submits agents' payments and accepts deposits' setup
    /// (C8's validator party).
    pub provider: String,
    /// The DSO party: the administrator of Canton Coin.
    pub dso: String,
    /// The ledger user our token belongs to. Empty: the participant takes it from the
    /// token.
    pub user_id: String,
}

/// One Canton participant.
pub struct Canton<T, A, S> {
    pub(crate) client: Client<T, A, S>,
    pub(crate) synchronizer: String,
    pub(crate) parties: Parties,
    pub(crate) registry: Option<T>,
    pub(crate) retries: RetryPolicy,
}

impl<T, A, S> Canton<T, A, S> {
    /// Acts on `synchronizer` through `client`, retrying as wallet-backend's defaults do.
    /// Enough to open accounts; agents and payments also need [`Canton::with_parties`]
    /// and [`Canton::with_registry`].
    pub fn new(client: Client<T, A, S>, synchronizer: impl Into<String>) -> Self {
        Canton {
            client,
            synchronizer: synchronizer.into(),
            parties: Parties::default(),
            registry: None,
            retries: RetryPolicy::DEFAULT,
        }
    }

    /// Acts as `parties`.
    pub fn with_parties(mut self, parties: Parties) -> Self {
        self.parties = parties;
        self
    }

    /// Reads Canton Coin's transfer registry (the DSO's Scan) through `registry`. It gets
    /// no token of ours.
    pub fn with_registry(mut self, registry: T) -> Self {
        self.registry = Some(registry);
        self
    }

    /// Uses `retries` instead of the default policy.
    pub fn with_retries(mut self, retries: RetryPolicy) -> Self {
        self.retries = retries;
        self
    }
}

/// What to look for among an account's active contracts.
pub(crate) enum Wanted<'a> {
    /// Contracts of a template, by package name.
    Template(&'a str),
    /// Contracts of a template, each with the blob that discloses it to others.
    Disclosable(&'a str),
    /// Contracts implementing an interface, each with its view.
    Interface(&'a str),
}

impl Wanted<'_> {
    fn filter(&self) -> Value {
        match self {
            Wanted::Template(id) => json!({"TemplateFilter": {"value": {
                "templateId": id, "includeCreatedEventBlob": false}}}),
            Wanted::Disclosable(id) => json!({"TemplateFilter": {"value": {
                "templateId": id, "includeCreatedEventBlob": true}}}),
            Wanted::Interface(id) => json!({"InterfaceFilter": {"value": {
                "interfaceId": id, "includeInterfaceView": true,
                "includeCreatedEventBlob": false}}}),
        }
    }
}

impl<T: Transport, A: TokenSource, S: Sleeper> Canton<T, A, S> {
    /// Where the ledger is now.
    pub(crate) async fn ledger_end(&self) -> Result<u64, LedgerError> {
        let answer = self
            .client
            .json(&Request::get(LEDGER_END), Call::read(), &self.retries)
            .await?;
        answer["offset"]
            .as_u64()
            .ok_or_else(|| unreadable("ledger end", "offset"))
    }

    /// The created events of `party`'s active contracts that are `wanted`, now.
    pub(crate) async fn active_contracts(
        &self,
        party: &str,
        wanted: Wanted<'_>,
    ) -> Result<Vec<Value>, LedgerError> {
        let offset = self.ledger_end().await?;
        let body = json!({
            "activeAtOffset": offset,
            "verbose": false,
            "eventFormat": {
                "filtersByParty": {
                    party: {"cumulative": [{"identifierFilter": wanted.filter()}]}
                },
                "verbose": false,
            },
        });
        // No `limit`: over its own maximum the participant refuses the read, and we fail
        // closed. A list cut short would make a live delegation look revoked.
        let mut answer = self
            .client
            .json(
                &Request::post(ACTIVE_CONTRACTS, body),
                Call::read(),
                &self.retries,
            )
            .await?;
        let entries = answer
            .as_array_mut()
            .ok_or_else(|| unreadable("active contracts", "list"))?;
        Ok(entries
            .iter_mut()
            .map(|entry| entry["contractEntry"]["JsActiveContract"]["createdEvent"].take())
            .filter(|created| created["contractId"].is_string())
            .collect())
    }

    /// Reads a submission's answer: the update it became, and where.
    pub(crate) fn read_committed(answer: &Value) -> Result<Committed, LedgerError> {
        match (
            answer["updateId"].as_str(),
            answer["completionOffset"].as_u64(),
        ) {
            (Some(update_id), Some(offset)) if !update_id.is_empty() => Ok(Committed {
                update_id: update_id.to_owned(),
                position: Some(LedgerPosition(offset)),
            }),
            // It answered 200, so it may well have committed: never a rejection.
            _ => Err(LedgerError::unknown(
                lg_rail::UnknownKind::Other,
                "the participant's submission answer has no update id",
            )),
        }
    }
}

impl<T, A, S> Ledger for Canton<T, A, S>
where
    T: Transport,
    A: TokenSource,
    S: Sleeper,
{
    async fn position(&self) -> Result<LedgerPosition, LedgerError> {
        self.ledger_end().await.map(LedgerPosition)
    }

    async fn outcome(
        &self,
        command: &str,
        account: &str,
        since: LedgerPosition,
    ) -> Result<Outcome, LedgerError> {
        let mut parties = vec![account];
        if !self.parties.provider.is_empty() && self.parties.provider != account {
            parties.push(&self.parties.provider);
        }
        let mut from = since.0;
        let mut refused = None;
        loop {
            let request = Request::post(
                COMPLETIONS,
                json!({
                    "userId": self.parties.user_id,
                    "parties": parties,
                    "beginExclusive": from,
                }),
            )
            .with_query("limit", COMPLETIONS_PAGE.to_string())
            .with_query("stream_idle_timeout_ms", COMPLETIONS_IDLE_MS.to_string())
            .with_timeout(Duration::from_secs(30));
            let answer = self
                .client
                .json(&request, Call::read(), &self.retries)
                .await?;
            let items = answer
                .as_array()
                .ok_or_else(|| unreadable("completions", "list"))?;
            let mut last = from;
            for item in items {
                let response = &item["completionResponse"];
                if let Some(offset) = response["OffsetCheckpoint"]["value"]["offset"].as_u64() {
                    last = last.max(offset);
                }
                let completion = &response["Completion"]["value"];
                let Some(offset) = completion["offset"].as_u64() else {
                    continue;
                };
                last = last.max(offset);
                if completion["commandId"] != command {
                    continue;
                }
                let code = completion["status"]["code"].as_i64().unwrap_or(0);
                if code == 0 {
                    // A success settles it, whatever refusals of a repeat came before.
                    return Ok(Outcome::Committed(Committed {
                        update_id: completion["updateId"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                        position: Some(LedgerPosition(offset)),
                    }));
                }
                let message = completion["status"]["message"].as_str().unwrap_or_default();
                let error = from_completion(code, message);
                if error.nothing_happened() {
                    refused = Some(error);
                }
            }
            if items.len() < COMPLETIONS_PAGE || last == from {
                break;
            }
            from = last;
        }
        Ok(refused.map_or(Outcome::Unseen, Outcome::Rejected))
    }
}

/// An answer that worked but can't be read: refused, since nothing was carried out on
/// its strength.
pub(crate) fn unreadable(what: &str, field: &str) -> LedgerError {
    LedgerError::rejected(
        RejectionKind::Other,
        format!("the participant's {what} answer has no readable {field}"),
    )
}
